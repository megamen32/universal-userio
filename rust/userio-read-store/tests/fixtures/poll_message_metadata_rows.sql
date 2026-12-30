INSERT INTO message_attachments(user_id,source,message_id,idx,kind,content_type,filename,size,provider_ref,provider_media_id)
 VALUES ('synthetic-owner','telegram','legacy:77',2,'image','image/png','picture.png',123,'fixture-image','fixture-media'),
 ('synthetic-owner','telegram','legacy:77',0,'telegram_routing','application/json','routing',NULL,'{"author_id":" 42 ","author_name":" Fixture Author ","addressed":true}',NULL),
 ('synthetic-owner','telegram','legacy:77',5,'voice','audio/ogg','audio.ogg',44,NULL,NULL),
 ('foreign-owner','telegram','legacy:77',1,'image','image/png','foreign.png',100,NULL,NULL);
