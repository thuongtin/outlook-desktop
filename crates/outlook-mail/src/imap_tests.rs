use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

use super::*;

#[test]
fn encodes_xoauth2_sasl_payload() {
    let encoded = encode_xoauth2("user@outlook.com", &SecretString::new("tok123"));
    let decoded = String::from_utf8(STANDARD.decode(encoded).unwrap()).unwrap();
    assert_eq!(
        decoded,
        "user=user@outlook.com\x01auth=Bearer tok123\x01\x01"
    );
}

#[tokio::test]
async fn mock_imap_session_authenticates_lists_and_fetches_messages() {
    let (client_io, server_io) = tokio::io::duplex(16 * 1024);

    let server_task = tokio::spawn(async move {
        let mut srv = BufReader::new(server_io);
        srv.get_mut()
            .write_all(b"* OK Outlook IMAP4rev1 ready\r\n")
            .await
            .unwrap();

        let mut line = String::new();
        while srv.read_line(&mut line).await.unwrap() > 0 {
            let parts: Vec<&str> = line.trim().splitn(2, ' ').collect();
            let tag = parts[0];
            let cmd = parts.get(1).copied().unwrap_or("");
            if cmd.starts_with("AUTHENTICATE XOAUTH2 ") {
                srv.get_mut()
                    .write_all(format!("{tag} OK AUTHENTICATE completed\r\n").as_bytes())
                    .await
                    .unwrap();
            } else if cmd.starts_with("LIST ") {
                srv.get_mut()
                    .write_all(
                        format!(
                            "* LIST (\\HasNoChildren) \"/\" \"INBOX\"\r\n\
                             * LIST (\\HasNoChildren) \"/\" \"Junk\"\r\n\
                             {tag} OK LIST completed\r\n"
                        )
                        .as_bytes(),
                    )
                    .await
                    .unwrap();
            } else if cmd.starts_with("STATUS ") {
                srv.get_mut()
                    .write_all(
                        format!(
                            "* STATUS \"INBOX\" (MESSAGES 42 UNSEEN 5)\r\n\
                             {tag} OK STATUS completed\r\n"
                        )
                        .as_bytes(),
                    )
                    .await
                    .unwrap();
            } else if cmd.starts_with("EXAMINE ") {
                srv.get_mut()
                    .write_all(
                        format!(
                            "* OK [UIDVALIDITY 77] UIDs valid\r\n\
                             {tag} OK [READ-ONLY] EXAMINE completed\r\n"
                        )
                        .as_bytes(),
                    )
                    .await
                    .unwrap();
            } else if cmd.starts_with("UID SEARCH") {
                srv.get_mut()
                    .write_all(
                        format!("* SEARCH 101 102\r\n{tag} OK SEARCH completed\r\n").as_bytes(),
                    )
                    .await
                    .unwrap();
            } else if cmd.starts_with("UID FETCH") {
                let hdr = b"From: Microsoft <sec@microsoft.com>\r\nSubject: Security code\r\nDate: Mon, 21 Dec 2026 05:00:00 +0000\r\n\r\n";
                let txt = b"Your single-use code is 854610";
                let resp = format!(
                    "* 1 FETCH (UID 102 FLAGS () RFC822.SIZE 512 BODY[HEADER.FIELDS (FROM TO CC SUBJECT DATE MESSAGE-ID)] {{{}}}\r\n{}\
                     BODY[TEXT]<0> {{{}}}\r\n{})\r\n{tag} OK FETCH completed\r\n",
                    hdr.len(),
                    String::from_utf8_lossy(hdr),
                    txt.len(),
                    String::from_utf8_lossy(txt),
                );
                srv.get_mut().write_all(resp.as_bytes()).await.unwrap();
            } else if cmd.starts_with("LOGOUT") {
                srv.get_mut()
                    .write_all(format!("* BYE\r\n{tag} OK LOGOUT\r\n").as_bytes())
                    .await
                    .unwrap();
                break;
            }
            line.clear();
        }
    });

    let mut client = ImapClient::new(client_io);
    client.read_greeting().await.unwrap();
    client
        .authenticate_xoauth2("alice@outlook.com", &SecretString::new("tok"))
        .await
        .unwrap();
    let folders = client.list_folders().await.unwrap();
    assert_eq!(folders.len(), 2);
    assert_eq!(folders[0].remote_id, "INBOX");
    assert_eq!(folders[0].total_count, 42);
    assert_eq!(folders[0].unread_count, 5);

    let msgs = client.fetch_latest("INBOX", 10).await.unwrap();
    assert_eq!(msgs.len(), 1);
    assert_eq!(msgs[0].remote_id, "INBOX:77:102");
    assert_eq!(
        parse_imap_remote_id(&msgs[0].remote_id),
        Some((Some(77), 102))
    );
    assert_eq!(parse_imap_remote_id("Junk:77:102"), Some((Some(77), 102)));
    assert_eq!(msgs[0].subject, "Security code");
    assert!(msgs[0].snippet.contains("854610"));
    client.logout().await.unwrap();
    server_task.await.unwrap();
}

#[tokio::test]
async fn fetch_raw_uid_rejects_mismatched_uidvalidity_before_uid_fetch() {
    let (client_io, server_io) = tokio::io::duplex(16 * 1024);

    let server_task = tokio::spawn(async move {
        let mut srv = BufReader::new(server_io);
        srv.get_mut().write_all(b"* OK Ready\r\n").await.unwrap();
        let mut line = String::new();
        while srv.read_line(&mut line).await.unwrap() > 0 {
            let parts: Vec<&str> = line.trim().splitn(2, ' ').collect();
            let tag = parts[0];
            let cmd = parts.get(1).copied().unwrap_or("");
            if cmd.starts_with("EXAMINE ") {
                srv.get_mut()
                    .write_all(
                        format!(
                            "* OK [UIDVALIDITY 88] UIDs valid\r\n\
                             {tag} OK [READ-ONLY] EXAMINE completed\r\n"
                        )
                        .as_bytes(),
                    )
                    .await
                    .unwrap();
            } else if cmd.starts_with("UID FETCH") {
                panic!("UID FETCH must not be sent when UIDVALIDITY mismatches");
            } else if cmd.starts_with("LOGOUT") {
                srv.get_mut()
                    .write_all(format!("* BYE\r\n{tag} OK LOGOUT\r\n").as_bytes())
                    .await
                    .unwrap();
                break;
            }
            line.clear();
        }
    });

    let mut client = ImapClient::new(client_io);
    client.read_greeting().await.unwrap();
    let err = client
        .fetch_raw_uid("INBOX", Some(77), 102, 1024 * 1024)
        .await
        .unwrap_err();
    assert!(err.to_string().contains("UIDVALIDITY"));
    client.logout().await.unwrap();
    server_task.await.unwrap();
}

#[test]
fn parse_fetch_metadata_decodes_base64_preview_for_otp_detection() {
    // Base64 of "Your single-use verification code is 854610"
    let b64_body = STANDARD.encode("Your single-use verification code is 854610");
    let raw_msg = format!(
        "From: Microsoft <sec@microsoft.com>\r\n\
         Subject: Security code\r\n\
         MIME-Version: 1.0\r\n\
         Content-Type: text/plain; charset=utf-8\r\n\
         Content-Transfer-Encoding: base64\r\n\r\n\
         {b64_body}\r\n"
    );
    let item = format!(
        "* 1 FETCH (UID 105 FLAGS () RFC822.SIZE 512 BODY[]<0> {{{}}}\r\n{})\r\n",
        raw_msg.len(),
        raw_msg
    );
    let meta = parse_fetch_metadata_item(item.as_bytes(), "INBOX", 77).expect("meta");
    assert_eq!(meta.remote_id, "INBOX:77:105");
    assert!(
        meta.snippet.contains("854610"),
        "decoded preview must contain plaintext OTP, got: {}",
        meta.snippet
    );
}

#[test]
fn parse_fetch_metadata_parses_uid_appearing_after_large_literal() {
    let padding = "x".repeat(1200);
    let raw_msg = format!(
        "From: Alerts <alerts@example.com>\r\n\
         Subject: Trailing UID check\r\n\r\n\
         {padding} code 739104\r\n"
    );
    // UID and FLAGS placed AFTER a >1200 byte literal.
    let item = format!(
        "* 1 FETCH (BODY[]<0> {{{}}}\r\n{} FLAGS (\\Seen) RFC822.SIZE 2048 UID 109)\r\n",
        raw_msg.len(),
        raw_msg
    );
    let meta = parse_fetch_metadata_item(item.as_bytes(), "INBOX", 77).expect("meta");
    assert_eq!(meta.remote_id, "INBOX:77:109");
    assert!(meta.is_read);
    assert_eq!(meta.size_bytes, 2048);
    assert_eq!(meta.subject, "Trailing UID check");
}

#[test]
fn parse_list_mailbox_name_unescapes_quoted_strings() {
    assert_eq!(
        parse_list_mailbox_name(r#"* LIST (\HasNoChildren) "/" "Quotes\"Inside\\Dir""#).as_deref(),
        Some(r#"Quotes"Inside\Dir"#)
    );
    assert_eq!(
        parse_list_mailbox_name(r#"* LIST (\HasNoChildren) "\\" "Folder\\Sub""#).as_deref(),
        Some(r#"Folder\Sub"#)
    );
    assert_eq!(
        parse_list_mailbox_name(r#"* LIST (\HasNoChildren) NIL INBOX"#).as_deref(),
        Some("INBOX")
    );
}

#[test]
fn the_junk_special_use_flag_is_read_from_the_list_flags_only() {
    assert!(has_junk_attribute(
        r#"* LIST (\HasNoChildren \Junk) "/" "Courrier indesirable""#
    ));
    assert!(!has_junk_attribute(r#"* LIST (\HasNoChildren) "/" "Junk""#));
}
