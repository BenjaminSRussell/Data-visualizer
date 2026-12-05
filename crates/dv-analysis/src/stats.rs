//! Minimal numpy/scipy replacements used by the statistical analyzer:
//! percentile, mean/std/median, histogram, Pearson r (+p-value) and Shapiro-Wilk.

use std::f64::consts::PI;

pub fn mean(a: &[f64]) -> f64 {
    // numpy uses pairwise summation; plain summation differs only at ~1e-16 relative.
    pairwise_sum(a) / a.len() as f64
}

fn pairwise_sum(a: &[f64]) -> f64 {
    if a.len() < 8 {
        return a.iter().sum();
    }
    if a.len() <= 128 {
        let mut r = [0.0f64; 8];
        r.copy_from_slice(&a[..8]);
        let mut i = 8;
        while i < a.len() - (a.len() % 8) {
            for j in 0..8 {
                r[j] += a[i + j];
            }
            i += 8;
        }
        let mut res = (r[0] + r[1]) + (r[2] + r[3]) + ((r[4] + r[5]) + (r[6] + r[7]));
        for x in &a[i..] {
            res += x;
        }
        return res;
    }
    let n2 = a.len() / 2 / 8 * 8;
    pairwise_sum(&a[..n2]) + pairwise_sum(&a[n2..])
}

/// Population standard deviation (`np.std`, ddof=0).
pub fn std(a: &[f64]) -> f64 {
    let m = mean(a);
    let sq: Vec<f64> = a.iter().map(|x| (x - m) * (x - m)).collect();
    mean(&sq).sqrt()
}

fn sorted(a: &[f64]) -> Vec<f64> {
    let mut v = a.to_vec();
    v.sort_by(|x, y| x.partial_cmp(y).unwrap_or(std::cmp::Ordering::Equal));
    v
}

pub fn median(a: &[f64]) -> f64 {
    let v = sorted(a);
    let n = v.len();
    if n % 2 == 1 {
        v[n / 2]
    } else {
        (v[n / 2 - 1] + v[n / 2]) / 2.0
    }
}

pub fn min(a: &[f64]) -> f64 {
    a.iter().cloned().fold(f64::INFINITY, f64::min)
}
pub fn max(a: &[f64]) -> f64 {
    a.iter().cloned().fold(f64::NEG_INFINITY, f64::max)
}

/// `np.percentile(a, q)` with linear interpolation.
pub fn percentile(a: &[f64], q: f64) -> f64 {
    let v = sorted(a);
    let n = v.len();
    let virtual_index = (n as f64 - 1.0) * (q / 100.0);
    let lo = virtual_index.floor();
    let t = virtual_index - lo;
    let (lo, hi) = (lo as usize, (lo as usize + 1).min(n - 1));
    let (x, y) = (v[lo], v[hi]);
    let diff = y - x;
    if t >= 0.5 {
        y - diff * (1.0 - t)
    } else {
        x + diff * t
    }
}

/// `np.histogram(data, bins=n)` -> (counts, bin_edges).
pub fn histogram(data: &[f64], bins: usize) -> (Vec<i64>, Vec<f64>) {
    let (mut first, mut last) = (min(data), max(data));
    if first == last {
        first -= 0.5;
        last += 0.5;
    }
    let step = (last - first) / bins as f64;
    let mut edges: Vec<f64> = (0..=bins).map(|i| i as f64 * step + first).collect();
    edges[bins] = last;
    let mut counts = vec![0i64; bins];
    let denom = last - first;
    for &x in data {
        let f = (x - first) / denom * bins as f64;
        let mut idx = f as i64;
        if idx == bins as i64 {
            idx -= 1;
        }
        let u = |i: i64| i.clamp(0, bins as i64) as usize;
        if x < edges[u(idx)] {
            idx -= 1;
        }
        if x >= edges[u(idx + 1)] && idx != bins as i64 - 1 {
            idx += 1;
        }
        counts[u(idx).min(bins - 1)] += 1;
    }
    (counts, edges)
}

// ---- special functions -------------------------------------------------------------

fn ln_gamma(x: f64) -> f64 {
    const G: f64 = 7.0;
    const C: [f64; 9] = [
        0.999_999_999_999_809_9,
        676.520_368_121_885_1,
        -1_259.139_216_722_402_8,
        771.323_428_777_653_1,
        -176.615_029_162_140_6,
        12.507_343_278_686_905,
        -0.138_571_095_265_720_12,
        9.984_369_578_019_572e-6,
        1.505_632_735_149_311_6e-7,
    ];
    if x < 0.5 {
        return (PI / (PI * x).sin()).ln() - ln_gamma(1.0 - x);
    }
    let x = x - 1.0;
    let mut a = C[0];
    let t = x + G + 0.5;
    for (i, c) in C.iter().enumerate().skip(1) {
        a += c / (x + i as f64);
    }
    0.5 * (2.0 * PI).ln() + (x + 0.5) * t.ln() - t + a.ln()
}

fn betacf(a: f64, b: f64, x: f64) -> f64 {
    let tiny = 1e-300;
    let (qab, qap, qam) = (a + b, a + 1.0, a - 1.0);
    let mut c = 1.0;
    let mut d = 1.0 - qab * x / qap;
    if d.abs() < tiny {
        d = tiny;
    }
    d = 1.0 / d;
    let mut h = d;
    for m in 1..100_000 {
        let m = m as f64;
        let m2 = 2.0 * m;
        let aa = m * (b - m) * x / ((qam + m2) * (a + m2));
        d = 1.0 + aa * d;
        if d.abs() < tiny {
            d = tiny;
        }
        c = 1.0 + aa / c;
        if c.abs() < tiny {
            c = tiny;
        }
        d = 1.0 / d;
        h *= d * c;
        let aa = -(a + m) * (qab + m) * x / ((a + m2) * (qap + m2));
        d = 1.0 + aa * d;
        if d.abs() < tiny {
            d = tiny;
        }
        c = 1.0 + aa / c;
        if c.abs() < tiny {
            c = tiny;
        }
        d = 1.0 / d;
        let del = d * c;
        h *= del;
        if (del - 1.0).abs() < 1e-16 {
            break;
        }
    }
    h
}

/// Regularised incomplete beta function `I_x(a, b)`.
pub fn betainc(a: f64, b: f64, x: f64) -> f64 {
    if x <= 0.0 {
        return 0.0;
    }
    if x >= 1.0 {
        return 1.0;
    }
    let bt = (ln_gamma(a + b) - ln_gamma(a) - ln_gamma(b) + a * x.ln() + b * (1.0 - x).ln()).exp();
    if x < (a + 1.0) / (a + b + 2.0) {
        bt * betacf(a, b, x) / a
    } else {
        1.0 - bt * betacf(b, a, 1.0 - x) / b
    }
}

/// Complementary error function.
pub fn erfc(x: f64) -> f64 {
    if x < 0.0 {
        return 2.0 - erfc(-x);
    }
    if x < 2.0 {
        // erf(x) = 2/sqrt(pi) * exp(-x^2) * sum 2^n x^(2n+1) / (2n+1)!!
        let mut term = x;
        let mut sum = x;
        let mut n = 0.0;
        while term.abs() > 1e-18 * sum.abs() {
            n += 1.0;
            term *= 2.0 * x * x / (2.0 * n + 1.0);
            sum += term;
            if n > 500.0 {
                break;
            }
        }
        return 1.0 - 2.0 / PI.sqrt() * (-x * x).exp() * sum;
    }
    // continued fraction (modified Lentz) for erfc, x >= 2
    let tiny = 1e-300;
    let mut f = x;
    let mut c = x;
    let mut d = 0.0;
    for k in 1..500 {
        let a = k as f64 / 2.0;
        d = x + a * d;
        if d == 0.0 {
            d = tiny;
        }
        c = x + a / c;
        if c == 0.0 {
            c = tiny;
        }
        d = 1.0 / d;
        let delta = c * d;
        f *= delta;
        if (delta - 1.0).abs() < 1e-16 {
            break;
        }
    }
    (-x * x).exp() / (f * PI.sqrt())
}

/// Standard normal CDF.
pub fn norm_cdf(z: f64) -> f64 {
    0.5 * erfc(-z / std::f64::consts::SQRT_2)
}

/// Standard normal upper tail.
pub fn norm_sf(z: f64) -> f64 {
    0.5 * erfc(z / std::f64::consts::SQRT_2)
}

/// Inverse standard normal CDF (Newton iterations on an accurate CDF).
pub fn norm_ppf(p: f64) -> f64 {
    if p <= 0.0 {
        return f64::NEG_INFINITY;
    }
    if p >= 1.0 {
        return f64::INFINITY;
    }
    let (q, sign) = if p < 0.5 { (p, -1.0) } else { (1.0 - p, 1.0) };
    // Abramowitz & Stegun 26.2.23 starting value for the upper tail q.
    let t = (-2.0 * q.ln()).sqrt();
    let mut z = t
        - (2.515517 + 0.802853 * t + 0.010328 * t * t)
            / (1.0 + 1.432788 * t + 0.189269 * t * t + 0.001308 * t * t * t);
    for _ in 0..8 {
        let err = norm_sf(z) - q;
        let pdf = (-0.5 * z * z).exp() / (2.0 * PI).sqrt();
        let step = err / pdf;
        z += step;
        if step.abs() < 1e-15 * z.abs().max(1.0) {
            break;
        }
    }
    sign * z
}

// ---- tests -------------------------------------------------------------------------

/// `scipy.stats.pearsonr` -> (r, p). NaN for constant input (scipy warns and returns NaN).
pub fn pearsonr(x: &[f64], y: &[f64]) -> (f64, f64) {
    let n = x.len();
    let (mx, my) = (mean(x), mean(y));
    let xm: Vec<f64> = x.iter().map(|v| v - mx).collect();
    let ym: Vec<f64> = y.iter().map(|v| v - my).collect();
    let nx = xm.iter().map(|v| v * v).sum::<f64>().sqrt();
    let ny = ym.iter().map(|v| v * v).sum::<f64>().sqrt();
    let const_x = x.iter().all(|v| *v == x[0]);
    let const_y = y.iter().all(|v| *v == y[0]);
    if const_x || const_y || nx == 0.0 || ny == 0.0 {
        return (f64::NAN, f64::NAN);
    }
    let r: f64 = xm.iter().zip(&ym).map(|(a, b)| (a / nx) * (b / ny)).sum();
    let r = r.clamp(-1.0, 1.0);
    if n == 2 {
        return (r.signum(), 1.0);
    }
    let ab = n as f64 / 2.0 - 1.0;
    let p = 2.0 * betainc(ab, ab, 0.5 * (1.0 - r.abs()));
    (r, p)
}

fn poly(cc: &[f64], x: f64) -> f64 {
    let nord = cc.len();
    let mut ret = cc[0];
    if nord > 1 {
        let mut p = x * cc[nord - 1];
        for j in (1..nord - 1).rev() {
            p = (p + cc[j]) * x;
        }
        ret += p;
    }
    ret
}

/// `scipy.stats.shapiro` -> (W, p) (Royston AS R94). Requires `3 <= n <= 5000`.
pub fn shapiro(x: &[f64]) -> (f64, f64) {
    let n = x.len();
    let y = sorted(x);
    let range = y[n - 1] - y[0];
    if range == 0.0 {
        return (1.0, 1.0);
    }
    let nn2 = n / 2;
    let an = n as f64;
    let mut a = vec![0.0f64; nn2 + 1];
    const C1: [f64; 6] = [0.0, 0.221157, -0.147981, -2.07119, 4.434685, -2.706056];
    const C2: [f64; 6] = [0.0, 0.042981, -0.293762, -1.752461, 5.682633, -3.582633];
    const C3: [f64; 4] = [0.544, -0.39978, 0.025054, -6.714e-4];
    const C4: [f64; 4] = [1.3822, -0.77857, 0.062767, -0.0020322];
    const C5: [f64; 4] = [-1.5861, -0.31082, -0.083751, 0.0038915];
    const C6: [f64; 3] = [-0.4803, -0.082676, 0.0030302];
    const G: [f64; 2] = [-2.273, 0.459];
    if n == 3 {
        a[1] = 0.5f64.sqrt();
    } else {
        let an25 = an + 0.25;
        let mut m = vec![0.0f64; nn2 + 1];
        let mut summ2 = 0.0;
        for (i, mi) in m.iter_mut().enumerate().skip(1) {
            *mi = norm_ppf((i as f64 - 0.375) / an25);
            summ2 += *mi * *mi;
        }
        summ2 *= 2.0;
        let ssumm2 = summ2.sqrt();
        let rsn = 1.0 / an.sqrt();
        let a1 = poly(&C1, rsn) - m[1] / ssumm2;
        let (i1, fac);
        if n > 5 {
            i1 = 3;
            let a2 = -m[2] / ssumm2 + poly(&C2, rsn);
            fac = ((summ2 - 2.0 * m[1] * m[1] - 2.0 * m[2] * m[2])
                / (1.0 - 2.0 * a1 * a1 - 2.0 * a2 * a2))
                .sqrt();
            a[2] = a2;
        } else {
            i1 = 2;
            fac = ((summ2 - 2.0 * m[1] * m[1]) / (1.0 - 2.0 * a1 * a1)).sqrt();
        }
        a[1] = a1;
        for i in i1..=nn2 {
            a[i] = -m[i] / fac;
        }
    }
    // coefficient for sorted position i (0-based)
    let coef = |i: usize| -> f64 {
        let j = n - 1 - i;
        if i == j {
            0.0
        } else if i < j {
            -a[i + 1]
        } else {
            a[j + 1]
        }
    };
    let xs: Vec<f64> = y.iter().map(|v| v / range).collect();
    let sx = xs.iter().sum::<f64>() / an;
    let sa = (0..n).map(coef).sum::<f64>() / an;
    let (mut ssa, mut ssx, mut sax) = (0.0, 0.0, 0.0);
    for (i, x) in xs.iter().enumerate() {
        let asa = coef(i) - sa;
        let xsx = x - sx;
        ssa += asa * asa;
        ssx += xsx * xsx;
        sax += asa * xsx;
    }
    let ssassx = (ssa * ssx).sqrt();
    let w1 = (ssassx - sax) * (ssassx + sax) / (ssa * ssx);
    let w = 1.0 - w1;
    if n == 3 {
        let pi6 = 1.909_859_317_102_74;
        let stqr = std::f64::consts::FRAC_PI_3;
        let pw = (pi6 * (w.sqrt().asin() - stqr)).max(0.0);
        return (w, pw);
    }
    let yv = w1.ln();
    let xx = an.ln();
    let (m, s, yy);
    if n <= 11 {
        let gamma = poly(&G, an);
        if yv >= gamma {
            return (w, 1e-99);
        }
        yy = -(gamma - yv).ln();
        m = poly(&C3, an);
        s = poly(&C4, an).exp();
    } else {
        yy = yv;
        m = poly(&C5, xx);
        s = poly(&C6, xx).exp();
    }
    (w, norm_sf((yy - m) / s))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shapiro_matches_scipy() {
        let (w, p) = shapiro(&[1., 2., 3., 4., 5., 6., 7., 8., 9., 10.]);
        assert!((w - 0.9701646110856056).abs() < 1e-9, "{w}");
        assert!((p - 0.8923673061902978).abs() < 1e-7, "{p}");
        let (w, p) = shapiro(&[0., 0., 0., 0., 0., 0., 0., 0., 1.]);
        assert!((w - 0.3898412978727055).abs() < 1e-9, "{w}");
        assert!((p - 3.2174928627621727e-07).abs() < 1e-9, "{p}");
        assert_eq!(shapiro(&[2.0; 10]), (1.0, 1.0));
    }

    #[test]
    fn pearson_matches_scipy() {
        let (r, p) = pearsonr(&[1., 2., 3., 4.], &[2., 1., 4., 3.]);
        assert!((r - 0.6).abs() < 1e-12 && (p - 0.4).abs() < 1e-9, "{r} {p}");
        assert_eq!(pearsonr(&[1., 2.], &[3., 5.]), (1.0, 1.0));
        assert!(pearsonr(&[1., 1., 1.], &[1., 2., 3.]).0.is_nan());
    }

    #[test]
    fn percentile_and_histogram() {
        assert_eq!(percentile(&[1., 2., 3., 4.], 25.0), 1.75);
        assert_eq!(median(&[1., 2., 3., 4.]), 2.5);
        let (c, e) = histogram(&[0., 1., 2., 3., 4.], 2);
        assert_eq!(c, vec![2, 3]);
        assert_eq!(e, vec![0., 2., 4.]);
    }

    #[test]
    fn normal_functions() {
        assert!((norm_ppf(0.975) - 1.959963984540054).abs() < 1e-12);
        assert!((norm_cdf(1.0) - 0.8413447460685429).abs() < 1e-14);
        assert!((norm_sf(4.0) - 3.167124183311992e-05).abs() < 1e-17);
    }
}
