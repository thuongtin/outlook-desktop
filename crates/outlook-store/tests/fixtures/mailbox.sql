-- Fixed synthetic v1 envelopes, key [42; 32], email a@example.invalid.
INSERT INTO accounts(id,email,protocol,auth_state,refresh_token_enc,access_token_enc,
                     access_expires_at,password_enc,unread_count,total_count,created_at,updated_at)
VALUES (7,'a@example.invalid','graph','ok',
        'v1.O6TxAVLCjo10XpQq.69CaXkr_-6QVVyGQEz2Rvo_u0r5nC5obLHxy6cvgBA',
        'v1.6kW03Nolq17rZq5m.cFrz4n7nU-wH32TpWNGhvr6iNIor87N5x9yB0mcB',5000,
        'v1.VMqT_Pv5-M4atYVk.gCEl5w8vetu0rJbEmoycL0VmNQ3oMy8LuiqtTYgK4fQ',12,25,1,2);
INSERT INTO accounts(id,email,protocol,enabled,created_at,updated_at)
VALUES (9,'b@example.invalid','imap',0,1,2);
INSERT INTO folders(id,account_id,remote_id,display_name,well_known_role,unread_count,total_count,
                    imap_uidvalidity,imap_last_uid,delta_link,updated_at)
VALUES (11,7,'folder-a','Inbox','inbox',12,25,NULL,NULL,'saved-delta',2),
       (12,7,'folder-b','Junk','junk',0,0,NULL,NULL,NULL,2),
       (13,9,'INBOX','Inbox','inbox',1,1,42,3,NULL,2);

WITH RECURSIVE old(n) AS (VALUES(1) UNION ALL SELECT n+1 FROM old WHERE n<25)
INSERT INTO messages(id,account_id,folder_id,remote_id,internet_message_id,received_at,first_seen_at,
                     subject,sender_email,to_recipients_json,is_read,body_text,raw_headers,
                     has_attachments,attachments_json,otp_code)
SELECT n,7,11,'id-'||n,'<m'||n||'@example.invalid>',100,101,'Saved '||n,'sender@example.invalid',
       '[{"name":"A","address":"a@example.invalid"}]', n%2,'cachedbody '||n,'X-Test: yes',1,
       '[{"index":0,"filename":"a.txt","content_type":"text/plain","size_bytes":5}]','123456'
FROM old;
INSERT INTO messages(account_id,folder_id,remote_id,received_at,first_seen_at)
VALUES (9,13,'INBOX:42:3',90,91);
INSERT INTO settings VALUES
 ('app_settings','{"check_interval_minutes":0,"max_concurrent_threads":3,"sync_top":37,"daily_keepalive_enabled":false,"default_interactive_protocol":"imap","allow_custom_client_id":true}'),
 ('extra','keep me');
