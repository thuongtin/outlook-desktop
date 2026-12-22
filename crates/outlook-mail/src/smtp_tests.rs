use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, DuplexStream};

use super::*;
use crate::reply_mime::tests::request;

/// What the fake server does at the step named by `at`.
#[derive(Clone, Copy)]
enum Fault {
    Reply(&'static str),
    Close,
}

struct Script {
    starttls: bool,
    at: &'static str,
    fault: Fault,
}

impl Script {
    fn ok() -> Self {
        Self {
            starttls: true,
            at: "",
            fault: Fault::Close,
        }
    }

    fn fault(at: &'static str, fault: Fault) -> Self {
        Self {
            at,
            fault,
            ..Self::ok()
        }
    }
}

/// Serves one session and returns every line received.
async fn serve(stream: DuplexStream, script: Script) -> Vec<String> {
    let mut stream = BufReader::new(stream);
    let mut seen = Vec::new();
    if stream.write_all(b"220 ready\r\n").await.is_err() {
        return seen;
    }
    let mut in_data = false;
    let mut line = String::new();
    loop {
        line.clear();
        if stream.read_line(&mut line).await.unwrap_or(0) == 0 {
            return seen;
        }
        let text = line.trim_end_matches(['\r', '\n']).to_owned();
        seen.push(text.clone());
        let (step, default) = if in_data {
            if text != "." {
                continue;
            }
            in_data = false;
            ("END", "250 queued")
        } else if text.starts_with("EHLO") {
            let hello = if script.starttls {
                "250-hello\r\n250-STARTTLS\r\n250 AUTH XOAUTH2"
            } else {
                "250-hello\r\n250 AUTH XOAUTH2"
            };
            ("EHLO", hello)
        } else if text == "STARTTLS" {
            ("STARTTLS", "220 go")
        } else if text.starts_with("AUTH") {
            ("AUTH", "235 ok")
        } else if text.starts_with("MAIL") {
            ("MAIL", "250 ok")
        } else if text.starts_with("RCPT TO:<team") {
            ("RCPT2", "250 ok")
        } else if text.starts_with("RCPT") {
            ("RCPT", "250 ok")
        } else if text == "DATA" {
            ("DATA", "354 go ahead")
        } else if text == "QUIT" {
            ("QUIT", "221 bye")
        } else if text.is_empty() {
            ("CHALLENGE", "535 5.7.3 Authentication unsuccessful")
        } else {
            ("OTHER", "250 ok")
        };
        let answer = if step == script.at {
            match script.fault {
                Fault::Reply(reply) => reply,
                Fault::Close => return seen,
            }
        } else {
            default
        };
        if step == "DATA" && answer.starts_with("354") {
            in_data = true;
        }
        if stream
            .write_all(format!("{answer}\r\n").as_bytes())
            .await
            .is_err()
        {
            return seen;
        }
    }
}

async fn run(script: Script) -> (SendOutcome, Vec<String>) {
    let (client, server) = tokio::io::duplex(64 * 1024);
    let server = tokio::spawn(serve(server, script));
    let envelope = Envelope::from_request(&request()).unwrap();
    let token = SecretString::new("test-token");
    let outcome = submit(
        client,
        |s| async move { Ok(s) },
        "me@example.com",
        &token,
        &envelope,
    )
    .await;
    (outcome, server.await.unwrap())
}

fn failed(code: &str) -> SendOutcome {
    SendOutcome::Failed(SendFailure::Rejected { code: code.into() })
}

#[tokio::test]
async fn delivers_to_every_recipient_and_ends_data_once() {
    let (outcome, lines) = run(Script::ok()).await;
    assert_eq!(outcome, SendOutcome::Accepted);
    assert!(lines.contains(&"RCPT TO:<shop@example.com>".to_owned()));
    assert!(lines.contains(&"RCPT TO:<team@example.com>".to_owned()));
    assert_eq!(lines.iter().filter(|l| *l == ".").count(), 1);
    assert_eq!(lines.last().map(String::as_str), Some("QUIT"));
}

#[test]
fn leading_dots_are_doubled() {
    assert_eq!(
        dot_stuffed(b".a\r\nb.\r\n.\r\n..c\r\n"),
        b"..a\r\nb.\r\n..\r\n...c"
    );
}

#[tokio::test]
async fn any_failure_before_the_end_marker_is_failed() {
    for step in ["EHLO", "STARTTLS", "AUTH", "MAIL", "RCPT", "DATA"] {
        let (outcome, _) = run(Script::fault(step, Fault::Close)).await;
        assert_eq!(outcome, not_sent("smtp_io"), "closed at {step}");
    }
    let (outcome, _) = run(Script::fault("DATA", Fault::Reply("554 no"))).await;
    assert_eq!(outcome, failed("smtp_554"));
}

#[tokio::test]
async fn losing_the_connection_after_the_end_marker_is_unknown() {
    let (outcome, _) = run(Script::fault("END", Fault::Close)).await;
    assert_eq!(
        outcome,
        SendOutcome::Unknown {
            code: "smtp_data_reply".into()
        }
    );
}

#[tokio::test]
async fn an_error_reply_after_data_is_failed() {
    for (reply, code) in [("451 later", "smtp_451"), ("550 no", "smtp_550")] {
        let (outcome, _) = run(Script::fault("END", Fault::Reply(reply))).await;
        assert_eq!(outcome, failed(code));
    }
}

#[tokio::test]
async fn one_refused_recipient_resets_without_sending() {
    let (outcome, lines) = run(Script::fault("RCPT2", Fault::Reply("550 unknown"))).await;
    assert_eq!(outcome, failed("recipient_rejected"));
    assert!(lines.contains(&"RSET".to_owned()));
    assert!(!lines.contains(&"DATA".to_owned()));
}

#[tokio::test]
async fn a_failing_quit_keeps_the_message_accepted() {
    let (outcome, _) = run(Script::fault("QUIT", Fault::Close)).await;
    assert_eq!(outcome, SendOutcome::Accepted);
}

#[tokio::test]
async fn stops_before_authenticating_without_starttls() {
    let script = Script {
        starttls: false,
        ..Script::ok()
    };
    let (outcome, lines) = run(script).await;
    assert_eq!(outcome, not_sent("starttls_missing"));
    assert!(!lines.iter().any(|l| l.starts_with("AUTH")));
}

#[tokio::test]
async fn reports_disabled_smtp_and_answers_the_oauth_challenge() {
    let disabled = "535 5.7.139 Authentication unsuccessful, SmtpClientAuthentication is disabled for the Mailbox";
    let (outcome, _) = run(Script::fault("AUTH", Fault::Reply(disabled))).await;
    assert_eq!(outcome, SendOutcome::Failed(SendFailure::SmtpDisabled));

    let challenge = Fault::Reply("334 eyJzdGF0dXMiOiI0MDEifQ==");
    let (outcome, lines) = run(Script::fault("AUTH", challenge)).await;
    assert_eq!(outcome, SendOutcome::Failed(SendFailure::Unauthorized));
    assert!(lines.contains(&String::new()));
}
