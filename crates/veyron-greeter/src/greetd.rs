//! The greetd protocol (`greetd-ipc(7)`) and the login conversation.
//!
//! Each message is JSON after its length as a native-endian `u32`. A login
//! creates a session for a user, answers PAM's questions (the password, and
//! any other the system asks), then starts the chosen command; greetd runs
//! it once the greeter exits.

use std::{
    io::{self, Read, Write},
    os::unix::net::UnixStream,
};

use serde::{Deserialize, Serialize};

/// Larger answers are not greetd's.
const MAX_MESSAGE: usize = 1 << 20;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Request {
    CreateSession { username: String },
    PostAuthMessageResponse { response: Option<String> },
    StartSession { cmd: Vec<String>, env: Vec<String> },
    CancelSession,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Response {
    Success,
    Error {
        error_type: ErrorType,
        description: String,
    },
    AuthMessage {
        auth_message_type: AuthKind,
        auth_message: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorType {
    AuthError,
    Error,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuthKind {
    /// A question whose answer may be shown (a user name, a code).
    Visible,
    /// A question whose answer is hidden (a password).
    Secret,
    Info,
    Error,
}

/// Something that answers greetd requests: the daemon, or a stand-in.
pub trait Daemon: Send {
    fn send(&mut self, request: &Request) -> io::Result<Response>;
}

pub fn write_message<W: Write, T: Serialize>(writer: &mut W, message: &T) -> io::Result<()> {
    let body = serde_json::to_vec(message)?;
    let length = u32::try_from(body.len())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "message too long"))?;
    writer.write_all(&length.to_ne_bytes())?;
    writer.write_all(&body)?;
    writer.flush()
}

pub fn read_message<R: Read, T: for<'de> Deserialize<'de>>(reader: &mut R) -> io::Result<T> {
    let mut length = [0; 4];
    reader.read_exact(&mut length)?;
    let length = u32::from_ne_bytes(length) as usize;
    if length > MAX_MESSAGE {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "message too long",
        ));
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body)?;
    Ok(serde_json::from_slice(&body)?)
}

/// greetd itself, at `$GREETD_SOCK`.
#[derive(Debug)]
pub struct Socket(UnixStream);

impl Socket {
    pub fn connect() -> io::Result<Self> {
        let path = std::env::var_os("GREETD_SOCK").ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                "GREETD_SOCK is not set: run me from greetd (or with --demo)",
            )
        })?;
        Ok(Self(UnixStream::connect(path)?))
    }
}

impl Daemon for Socket {
    fn send(&mut self, request: &Request) -> io::Result<Response> {
        write_message(&mut self.0, request)?;
        read_message(&mut self.0)
    }
}

/// A stand-in for trying the screen: any user, the password `demo`.
#[derive(Debug, Default)]
pub struct Demo {
    asked: bool,
}

impl Daemon for Demo {
    fn send(&mut self, request: &Request) -> io::Result<Response> {
        Ok(match request {
            Request::CreateSession { .. } => {
                self.asked = true;
                Response::AuthMessage {
                    auth_message_type: AuthKind::Secret,
                    auth_message: "Password: ".into(),
                }
            }
            Request::PostAuthMessageResponse { response } if self.asked => {
                self.asked = false;
                if response.as_deref() == Some("demo") {
                    Response::Success
                } else {
                    Response::Error {
                        error_type: ErrorType::AuthError,
                        description: "Authentication failure".into(),
                    }
                }
            }
            Request::PostAuthMessageResponse { .. } => Response::Error {
                error_type: ErrorType::Error,
                description: "no question was asked".into(),
            },
            Request::StartSession { .. } | Request::CancelSession => Response::Success,
        })
    }
}

/// Where a login stands after a step.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    /// The session starts when the greeter exits.
    Started,
    /// Another question from the system (after the password).
    Ask { prompt: String, secret: bool },
    /// Wrong password (or another refusal from PAM).
    Refused,
    /// Something else went wrong.
    Failed(String),
}

/// One login conversation.
pub struct Login {
    daemon: Box<dyn Daemon>,
    /// The answer to the first hidden question.
    password: Option<String>,
    cmd: Vec<String>,
    env: Vec<String>,
    /// What the system said along the way (PAM info and error lines).
    pub notes: Vec<String>,
    /// A session exists in greetd and must be cancelled before another.
    open: bool,
}

impl std::fmt::Debug for Login {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Login")
            .field("cmd", &self.cmd)
            .field("open", &self.open)
            .finish_non_exhaustive()
    }
}

impl Login {
    pub fn new(daemon: Box<dyn Daemon>) -> Self {
        Self {
            daemon,
            password: None,
            cmd: Vec::new(),
            env: Vec::new(),
            notes: Vec::new(),
            open: false,
        }
    }

    /// Log `user` in with `password`, to run `cmd` with `env`.
    pub fn begin(
        &mut self,
        user: &str,
        password: String,
        cmd: Vec<String>,
        env: Vec<String>,
    ) -> Step {
        self.cancel();
        self.notes.clear();
        self.password = Some(password);
        self.cmd = cmd;
        self.env = env;
        self.open = true;
        let response = self.daemon.send(&Request::CreateSession {
            username: user.to_string(),
        });
        self.drive(response)
    }

    /// Answer the question [`Step::Ask`] put.
    pub fn answer(&mut self, text: String) -> Step {
        let response = self.daemon.send(&Request::PostAuthMessageResponse {
            response: Some(text),
        });
        self.drive(response)
    }

    /// Drop the session being set up, if any.
    pub fn cancel(&mut self) {
        if std::mem::take(&mut self.open) {
            let _ = self.daemon.send(&Request::CancelSession);
        }
        self.password = None;
    }

    fn drive(&mut self, mut response: io::Result<Response>) -> Step {
        loop {
            let reply = match response {
                Err(error) => {
                    self.cancel();
                    return Step::Failed(error.to_string());
                }
                Ok(Response::AuthMessage {
                    auth_message_type: kind @ (AuthKind::Secret | AuthKind::Visible),
                    auth_message,
                }) => match (kind, self.password.take()) {
                    (AuthKind::Secret, Some(password)) => Some(password),
                    (_, password) => {
                        // Kept for a hidden question that may follow.
                        self.password = password;
                        return Step::Ask {
                            prompt: auth_message.trim().to_string(),
                            secret: kind == AuthKind::Secret,
                        };
                    }
                },
                Ok(Response::AuthMessage { auth_message, .. }) => {
                    let note = auth_message.trim();
                    if !note.is_empty() {
                        self.notes.push(note.to_string());
                    }
                    None
                }
                Ok(Response::Success) if !self.cmd.is_empty() => {
                    let request = Request::StartSession {
                        cmd: std::mem::take(&mut self.cmd),
                        env: std::mem::take(&mut self.env),
                    };
                    response = self.daemon.send(&request);
                    match response {
                        Ok(Response::Success) => {
                            self.open = false;
                            return Step::Started;
                        }
                        _ => continue,
                    }
                }
                Ok(Response::Success) => {
                    // A second success with nothing left to start.
                    self.cancel();
                    return Step::Failed("greetd answered out of order".into());
                }
                Ok(Response::Error {
                    error_type: ErrorType::AuthError,
                    ..
                }) => {
                    self.cancel();
                    return Step::Refused;
                }
                Ok(Response::Error { description, .. }) => {
                    self.cancel();
                    return Step::Failed(description);
                }
            };
            response = self
                .daemon
                .send(&Request::PostAuthMessageResponse { response: reply });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{collections::VecDeque, io::Cursor};

    #[test]
    fn messages_are_length_prefixed_json() {
        let mut buffer = Vec::new();
        write_message(
            &mut buffer,
            &Request::CreateSession {
                username: "pablo".into(),
            },
        )
        .expect("writes");
        let body = br#"{"type":"create_session","username":"pablo"}"#;
        assert_eq!(&buffer[..4], &(body.len() as u32).to_ne_bytes());
        assert_eq!(&buffer[4..], body);

        let answer =
            br#"{"type":"auth_message","auth_message_type":"secret","auth_message":"Password: "}"#;
        let mut framed = (answer.len() as u32).to_ne_bytes().to_vec();
        framed.extend_from_slice(answer);
        let read: Response = read_message(&mut Cursor::new(framed)).expect("reads");
        assert_eq!(
            read,
            Response::AuthMessage {
                auth_message_type: AuthKind::Secret,
                auth_message: "Password: ".into()
            }
        );
        let error = br#"{"type":"error","error_type":"auth_error","description":"no"}"#;
        let mut framed = (error.len() as u32).to_ne_bytes().to_vec();
        framed.extend_from_slice(error);
        assert!(matches!(
            read_message::<_, Response>(&mut Cursor::new(framed)),
            Ok(Response::Error {
                error_type: ErrorType::AuthError,
                ..
            })
        ));
        let huge = u32::MAX.to_ne_bytes().to_vec();
        assert!(read_message::<_, Response>(&mut Cursor::new(huge)).is_err());
    }

    /// Answers from a script and keeps what it was asked.
    struct Script {
        answers: VecDeque<Response>,
        asked: std::sync::Arc<std::sync::Mutex<Vec<Request>>>,
    }

    impl Daemon for Script {
        fn send(&mut self, request: &Request) -> io::Result<Response> {
            self.asked.lock().expect("lock").push(request.clone());
            self.answers
                .pop_front()
                .ok_or_else(|| io::Error::new(io::ErrorKind::UnexpectedEof, "script ended"))
        }
    }

    fn scripted(answers: Vec<Response>) -> (Login, std::sync::Arc<std::sync::Mutex<Vec<Request>>>) {
        let asked = std::sync::Arc::default();
        let login = Login::new(Box::new(Script {
            answers: answers.into(),
            asked: std::sync::Arc::clone(&asked),
        }));
        (login, asked)
    }

    fn secret(text: &str) -> Response {
        Response::AuthMessage {
            auth_message_type: AuthKind::Secret,
            auth_message: text.into(),
        }
    }

    #[test]
    fn a_password_login_starts_the_session() {
        let (mut login, asked) = scripted(vec![
            secret("Password: "),
            Response::Success,
            Response::Success,
        ]);
        let step = login.begin(
            "pablo",
            "hunter2".into(),
            vec!["veyron".into()],
            vec!["A=1".into()],
        );
        assert_eq!(step, Step::Started);
        assert_eq!(
            *asked.lock().expect("lock"),
            vec![
                Request::CreateSession {
                    username: "pablo".into()
                },
                Request::PostAuthMessageResponse {
                    response: Some("hunter2".into())
                },
                Request::StartSession {
                    cmd: vec!["veyron".into()],
                    env: vec!["A=1".into()]
                },
            ]
        );
    }

    #[test]
    fn a_wrong_password_is_refused_and_the_session_cancelled() {
        let (mut login, asked) = scripted(vec![
            secret("Password: "),
            Response::Error {
                error_type: ErrorType::AuthError,
                description: "Authentication failure".into(),
            },
            Response::Success,
        ]);
        assert_eq!(
            login.begin("pablo", "nope".into(), vec!["veyron".into()], Vec::new()),
            Step::Refused
        );
        assert_eq!(
            asked.lock().expect("lock").last(),
            Some(&Request::CancelSession)
        );
    }

    #[test]
    fn info_is_kept_and_a_second_question_comes_back_to_the_screen() {
        let (mut login, asked) = scripted(vec![
            Response::AuthMessage {
                auth_message_type: AuthKind::Info,
                auth_message: "Last login: yesterday".into(),
            },
            secret("Password: "),
            Response::AuthMessage {
                auth_message_type: AuthKind::Visible,
                auth_message: "Code: ".into(),
            },
            Response::Success,
            Response::Success,
        ]);
        let step = login.begin("pablo", "pw".into(), vec!["veyron".into()], Vec::new());
        assert_eq!(
            step,
            Step::Ask {
                prompt: "Code:".into(),
                secret: false
            }
        );
        assert_eq!(login.notes, vec!["Last login: yesterday".to_string()]);
        assert_eq!(login.answer("123456".into()), Step::Started);
        let asked = asked.lock().expect("lock");
        assert_eq!(
            asked[1],
            Request::PostAuthMessageResponse { response: None },
            "info is acknowledged with no answer"
        );
        assert_eq!(
            asked[3],
            Request::PostAuthMessageResponse {
                response: Some("123456".into())
            }
        );
    }

    #[test]
    fn a_lost_daemon_fails_instead_of_hanging() {
        let (mut login, _) = scripted(Vec::new());
        assert!(matches!(
            login.begin("pablo", "pw".into(), vec!["veyron".into()], Vec::new()),
            Step::Failed(_)
        ));
    }

    #[test]
    fn the_demo_takes_only_its_password() {
        let mut login = Login::new(Box::new(Demo::default()));
        assert_eq!(
            login.begin("ana", "wrong".into(), vec!["x".into()], Vec::new()),
            Step::Refused
        );
        assert_eq!(
            login.begin("ana", "demo".into(), vec!["x".into()], Vec::new()),
            Step::Started
        );
    }

    #[test]
    fn talks_to_a_daemon_over_a_socket() {
        let (ours, theirs) = UnixStream::pair().expect("pair");
        let daemon = std::thread::spawn(move || {
            let mut stream = theirs;
            let mut fake = Demo::default();
            for _ in 0..3 {
                let request: Request = read_message(&mut stream).expect("request");
                let response = fake.send(&request).expect("answer");
                write_message(&mut stream, &response).expect("response");
            }
        });
        let mut login = Login::new(Box::new(Socket(ours)));
        assert_eq!(
            login.begin("ana", "demo".into(), vec!["veyron".into()], Vec::new()),
            Step::Started
        );
        daemon.join().expect("daemon");
    }
}
