//! One try at the password, through polkit's helper. Since polkit 126 the
//! helper runs behind a socket systemd starts on demand; older systems
//! still have it setuid, run as a child. Either way it speaks the same lines:
//! the agent names the user and the cookie, the helper relays PAM's
//! questions (`PAM_PROMPT_ECHO_OFF Password: `) and ends with `SUCCESS` or
//! `FAILURE`. On success the helper itself tells polkitd.

use std::{
    io::{self, BufRead, BufReader, Write},
    os::unix::net::UnixStream,
    process::{Command, Stdio},
    time::Duration,
};

const SOCKET: &str = "/run/polkit/agent-helper.socket";
const HELPER: &str = "/usr/lib/polkit-1/polkit-agent-helper-1";
/// PAM waits a few seconds after a wrong password; more than this is stuck.
const PATIENCE: Duration = Duration::from_secs(60);

#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    Success,
    /// What PAM said along the way (`PAM_ERROR_MSG`, `PAM_TEXT_INFO`), if anything.
    Failure(Vec<String>),
}

/// Try `password` for `user` on the request `cookie` names.
pub fn authenticate(user: &str, cookie: &str, password: &str) -> io::Result<Outcome> {
    match UnixStream::connect(SOCKET) {
        Ok(stream) => {
            stream.set_read_timeout(Some(PATIENCE))?;
            let reader = BufReader::new(stream.try_clone()?);
            converse(reader, stream, &[user, cookie], user, password)
        }
        Err(_) => {
            // An older polkit: the setuid helper, cookie on its input.
            let mut child = Command::new(HELPER)
                .arg(user)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()?;
            let stdin = child
                .stdin
                .take()
                .ok_or_else(|| io::Error::other("no helper input"))?;
            let stdout = child
                .stdout
                .take()
                .ok_or_else(|| io::Error::other("no helper output"))?;
            let outcome = converse(BufReader::new(stdout), stdin, &[cookie], user, password);
            let _ = child.wait();
            outcome
        }
    }
}

/// The helper's side of the talk, over any pair of streams.
fn converse<R: BufRead, W: Write>(
    mut reader: R,
    mut writer: W,
    preamble: &[&str],
    user: &str,
    password: &str,
) -> io::Result<Outcome> {
    for line in preamble {
        writeln!(writer, "{line}")?;
    }
    writer.flush()?;
    let mut messages = Vec::new();
    let mut answered = false;
    let mut line = String::new();
    loop {
        line.clear();
        if reader.read_line(&mut line)? == 0 {
            return Ok(Outcome::Failure(messages));
        }
        let text = line.trim_end_matches('\n');
        if text == "SUCCESS" {
            return Ok(Outcome::Success);
        }
        if text == "FAILURE" {
            return Ok(Outcome::Failure(messages));
        }
        if text.starts_with("PAM_PROMPT_ECHO_OFF") {
            // The password once. A second hidden question (a one-time
            // code) is not something this dialog asks: answer empty, so
            // PAM fails instead of waiting forever.
            if answered {
                writeln!(writer)?;
            } else {
                writeln!(writer, "{password}")?;
                answered = true;
            }
            writer.flush()?;
        } else if text.starts_with("PAM_PROMPT_ECHO_ON") {
            // A visible question is the login name.
            writeln!(writer, "{user}")?;
            writer.flush()?;
        } else if let Some(message) = text
            .strip_prefix("PAM_ERROR_MSG ")
            .or_else(|| text.strip_prefix("PAM_TEXT_INFO "))
        {
            let message = message.trim();
            if !message.is_empty() {
                messages.push(message.to_string());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn talk(helper_says: &str) -> (Outcome, String) {
        let mut sent = Vec::new();
        let outcome = converse(
            helper_says.as_bytes(),
            &mut sent,
            &["pablo", "cookie-1"],
            "pablo",
            "s3cret",
        )
        .expect("talk");
        (outcome, String::from_utf8(sent).expect("utf-8"))
    }

    #[test]
    fn the_password_answers_the_hidden_question() {
        let (outcome, sent) = talk("PAM_PROMPT_ECHO_OFF Password: \nSUCCESS\n");
        assert_eq!(outcome, Outcome::Success);
        assert_eq!(sent, "pablo\ncookie-1\ns3cret\n");
    }

    #[test]
    fn a_wrong_password_fails_with_what_pam_said() {
        let (outcome, _) =
            talk("PAM_PROMPT_ECHO_OFF Password: \nPAM_ERROR_MSG Authentication failure\nFAILURE\n");
        assert_eq!(
            outcome,
            Outcome::Failure(vec!["Authentication failure".to_string()])
        );
    }

    #[test]
    fn the_password_is_given_once_and_the_name_to_a_visible_question() {
        let (outcome, sent) = talk(
            "PAM_PROMPT_ECHO_ON login: \nPAM_PROMPT_ECHO_OFF Password: \nPAM_PROMPT_ECHO_OFF Code: \nFAILURE\n",
        );
        assert_eq!(outcome, Outcome::Failure(Vec::new()));
        assert_eq!(sent, "pablo\ncookie-1\npablo\ns3cret\n\n");
    }

    #[test]
    fn a_helper_that_hangs_up_is_a_failure() {
        assert_eq!(
            talk("PAM_PROMPT_ECHO_OFF Password: \n").0,
            Outcome::Failure(Vec::new())
        );
    }
}
