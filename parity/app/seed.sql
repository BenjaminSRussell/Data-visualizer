-- Shared seed data for the parity harness (SQLite). Schema comes from
-- crates/dv-app/migrations/sqlite/*.sql (+ schema_migrations). Data only here.
INSERT INTO urls (id,url,domain,path,last_crawled,status_code,content_type,file_extension,created_at,updated_at) VALUES
 (1,'https://a.example/','a.example','/','2024-01-01 10:00:00',200,'text/html; charset=utf-8','html','2024-01-01 09:00:00','2024-01-01 09:00:00'),
 (2,'https://a.example/x.pdf','a.example','/x.pdf','2024-01-02 11:30:15',200,'application/pdf','pdf','2024-01-01 09:00:00','2024-01-01 09:00:00'),
 (3,'https://a.example/missing','a.example','/missing','2024-01-03 12:00:00',404,'text/html','html','2024-01-01 09:00:00','2024-01-01 09:00:00'),
 (4,'https://b.example/','b.example','/','2024-02-01 08:00:00',200,'text/html','html','2024-01-01 09:00:00','2024-01-01 09:00:00'),
 (5,'https://b.example/err','b.example','/err','2024-02-02 08:00:00',500,'text/plain','txt','2024-01-01 09:00:00','2024-01-01 09:00:00'),
 (6,'https://c.example/','c.example','/','2024-03-01 00:00:00',200,'text/html','html','2024-01-01 09:00:00','2024-01-01 09:00:00'),
 (7,'https://nodomain.example/q',NULL,'/q',NULL,NULL,NULL,NULL,'2024-01-01 09:00:00','2024-01-01 09:00:00');
INSERT INTO classifications (id,url_id,category,confidence,model_version,created_at) VALUES
 (1,1,'landing',0.95,'v1','2024-01-05 10:00:00'),
 (2,1,'marketing',0.5,'v1','2024-01-06 10:00:00'),
 (3,2,'document',0.8,'v2','2024-01-07 10:00:00');
INSERT INTO page_metadata (id,url_id,title,description,keywords,language,word_count,has_images,has_videos,has_forms,extracted_at) VALUES
 (1,1,'Home','The home page',NULL,'en',120,TRUE,FALSE,TRUE,'2024-01-08 10:00:00'),
 (2,4,'B Home',NULL,NULL,'fr',42,FALSE,FALSE,FALSE,'2024-01-09 10:00:00');
INSERT INTO patterns (id,pattern_type,pattern_value,frequency,confidence,discovered_at) VALUES
 (1,'path','/blog/*',50,0.9,'2024-01-10 10:00:00'),
 (2,'path','/docs/*',30,0.8,'2024-01-11 10:00:00'),
 (3,'param','utm_source',90,0.7,'2024-01-12 10:00:00'),
 (4,'ext','pdf',10,0.6,'2024-01-13 10:00:00');
INSERT INTO crawl_sessions (id,session_id,total_urls,processed_urls,failed_urls,started_at,completed_at,status) VALUES
 (1,'sess-1',100,100,2,'2024-02-01 00:00:00','2024-02-01 01:00:00','completed'),
 (2,'sess-2',50,20,1,'2024-02-02 00:00:00',NULL,'processing'),
 (3,'sess-3',10,10,0,'2024-02-03 00:00:00','2024-02-03 00:10:00','completed');
INSERT INTO dataset_registry (id,name,source_uri,ingested_at,row_count,schema_hash,sla_hours) VALUES
 (1,'old_ds','s3://x/old','2020-01-01 00:00:00',10,'abc',24),
 (2,'new_ds','s3://x/new','2999-01-01 00:00:00',5,'def',168);
INSERT INTO dashboards (id,name,layout_json,owner,updated_at) VALUES
 (1,'first','{"widgets": [1, 2]}','alice','2024-03-01 00:00:00'),
 (2,'second','{}','local','2024-03-02 00:00:00');
INSERT INTO saved_queries (id,name,sql,owner,created_at) VALUES
 (1,'count urls','SELECT COUNT(*) AS n FROM urls','local','2024-03-01 00:00:00'),
 (2,'bad','DELETE FROM urls','local','2024-03-02 00:00:00');
