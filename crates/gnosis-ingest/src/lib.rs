//! A single-concept interview. The host supplies evidence, checks and persistence.

use std::collections::BTreeMap;
use std::fmt::Write;
use std::path::PathBuf;

use anyhow::{Result, bail, ensure};
use serde::{Deserialize, Serialize};

pub const REPAIR_LIMIT: usize = 3;

#[derive(Debug, Serialize, Deserialize)]
pub struct Source {
    pub path: PathBuf,
    pub text: String,
}

#[derive(Default, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Clarification {
    pub expert: String,
    pub intent: String,
    pub implementation: String,
    pub boundary: String,
    pub expected: String,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Exchange {
    pub question: String,
    pub expert: String,
    pub answer: String,
}

#[derive(Default, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Proposal {
    pub author: String,
    pub path: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub title: String,
    #[serde(default)]
    pub fields: BTreeMap<String, serde_json::Value>,
    pub body: String,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Check {
    pub snapshot: String,
    pub blocked: bool,
    pub conflicts: bool,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Draft {
    pub path: String,
    pub markdown: String,
    pub check: Check,
    conflicts_answered: bool,
    answers: usize,
}

#[derive(Default, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Review {
    pub reviewer: String,
    pub outcome: String,
    pub reasoning: String,
    pub verdict: String,
}

/// Handoffs never carry instructions to publish or run a command.
#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum Response {
    Clarify(Clarification),
    Answer { expert: String, answer: String },
    Draft(Proposal),
    Review(Review),
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Reply {
    pub token: String,
    pub response: Response,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    Clarify,
    Answer,
    Draft,
    Review,
    Repair,
    Exhausted,
    Decide,
    Accepted,
    Cancelled,
    Rejected,
    Stale,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Session {
    pub id: String,
    pub root: PathBuf,
    pub pack: String,
    pub owner: String,
    pub sources: Vec<Source>,
    pub clarification: Option<Clarification>,
    pub question: Option<String>,
    pub exchanges: Vec<Exchange>,
    pub draft: Option<Draft>,
    pub authors: Vec<String>,
    pub review: Option<Review>,
    revision: u64,
    closed: Option<Stage>,
}

fn required(fields: &[&str]) -> Result<()> {
    ensure!(
        fields.iter().all(|s| !s.trim().is_empty()),
        "fill in every field; state unknowns explicitly"
    );
    Ok(())
}

impl Session {
    pub fn new(
        id: String,
        root: PathBuf,
        pack: String,
        owner: String,
        sources: Vec<Source>,
    ) -> Self {
        Self {
            id,
            root,
            pack,
            owner,
            sources,
            clarification: None,
            question: None,
            exchanges: vec![],
            draft: None,
            authors: vec![],
            review: None,
            revision: 0,
            closed: None,
        }
    }

    pub fn repairs(&self) -> usize {
        self.authors.len().saturating_sub(1)
    }

    pub fn is_closed(&self) -> bool {
        self.closed.is_some()
    }

    pub fn pending_question(&self) -> Option<&str> {
        if let Some(question) = &self.question {
            return Some(question);
        }
        let draft = self.draft.as_ref()?;
        (draft.check.conflicts && !draft.check.blocked && !draft.conflicts_answered)
            .then_some("For each possible conflict shown, which rule applies, to whom and from when? Explain whether the draft needs revision.")
    }

    pub fn stage(&self) -> Stage {
        if let Some(end) = self.closed {
            return end;
        }
        if self.pending_question().is_some() {
            return Stage::Answer;
        }
        if self.clarification.is_none() {
            return Stage::Clarify;
        }
        let Some(draft) = &self.draft else {
            return Stage::Draft;
        };
        if draft.check.blocked
            || draft.answers != self.exchanges.len()
            || self.review.as_ref().is_some_and(|r| r.verdict == "revise")
        {
            return if self.repairs() >= REPAIR_LIMIT {
                Stage::Exhausted
            } else {
                Stage::Repair
            };
        }
        if self.review.is_none() {
            Stage::Review
        } else {
            Stage::Decide
        }
    }

    /// Bind every response to this session, its evidence and the exact checked revision.
    pub fn token(&self) -> Result<String> {
        Ok(blake3::hash(&serde_json::to_vec(self)?).to_string())
    }

    pub fn template(&self) -> Result<Option<Reply>> {
        let response = match self.stage() {
            Stage::Clarify => Response::Clarify(Clarification::default()),
            Stage::Answer => Response::Answer {
                expert: String::new(),
                answer: String::new(),
            },
            Stage::Draft | Stage::Repair => Response::Draft(Proposal::default()),
            Stage::Review => Response::Review(Review::default()),
            _ => return Ok(None),
        };
        Ok(Some(Reply {
            token: self.token()?,
            response,
        }))
    }

    pub fn ask(&mut self, question: String) -> Result<()> {
        ensure!(
            self.closed.is_none() && self.pending_question().is_none(),
            "cannot ask another question now"
        );
        required(&[&question])?;
        self.question = Some(question);
        self.revision += 1;
        Ok(())
    }

    pub fn submit(
        &mut self,
        reply: Reply,
        check: impl FnOnce(&str, &[u8]) -> Result<Check>,
    ) -> Result<()> {
        ensure!(
            reply.token == self.token()?,
            "stale or unrelated reply; resume for the current request"
        );
        match (self.stage(), reply.response) {
            (Stage::Clarify, Response::Clarify(c)) => {
                required(&[
                    &c.expert,
                    &c.intent,
                    &c.implementation,
                    &c.boundary,
                    &c.expected,
                ])?;
                self.clarification = Some(c);
            }
            (Stage::Answer, Response::Answer { expert, answer }) => {
                required(&[&expert, &answer])?;
                let question = self.pending_question().unwrap().to_owned();
                if self.question.take().is_none() {
                    let draft = self.draft.as_mut().unwrap();
                    draft.conflicts_answered = true;
                    draft.answers += 1;
                }
                self.exchanges.push(Exchange {
                    question,
                    expert,
                    answer,
                });
            }
            (Stage::Draft | Stage::Repair, Response::Draft(p)) => {
                required(&[&p.author, &p.path, &p.kind, &p.title, &p.body])?;
                let mut markdown = gnosis_core::concept::template(&p.kind, &p.title, &p.body)?;
                // JSON values are valid YAML flow values. Quote keys too, so a
                // profile field cannot inject another header or close the fence.
                let mut fields = String::new();
                for (key, value) in p.fields {
                    ensure!(
                        !key.trim().is_empty()
                            && !matches!(key.as_str(), "type" | "title" | "status"),
                        "use fields for additional metadata, not type, title or status"
                    );
                    writeln!(&mut fields, "{}: {value}", serde_json::to_string(&key)?)?;
                }
                markdown.insert_str("---\n".len(), &fields);
                let check = check(&p.path, markdown.as_bytes())?;
                self.draft = Some(Draft {
                    path: p.path,
                    markdown,
                    check,
                    conflicts_answered: false,
                    answers: self.exchanges.len(),
                });
                self.authors.push(p.author);
                self.review = None;
            }
            (Stage::Review, Response::Review(r)) => {
                required(&[&r.reviewer, &r.outcome, &r.reasoning])?;
                ensure!(
                    matches!(r.verdict.as_str(), "pass" | "revise"),
                    "verdict must be pass or revise"
                );
                let reviewer = r.reviewer.trim().to_lowercase();
                ensure!(
                    !self
                        .authors
                        .iter()
                        .chain(self.clarification.iter().map(|c| &c.expert))
                        .chain(self.exchanges.iter().map(|e| &e.expert))
                        .any(|name| name.trim().to_lowercase() == reviewer),
                    "ask an independent reader, not a draft author or interview participant"
                );
                self.review = Some(r);
            }
            _ => bail!(
                "unexpected response for {:?}; use the current template",
                self.stage()
            ),
        }
        self.revision += 1;
        Ok(())
    }

    /// Never reuse a passing review after a workspace or policy change, even if later reverted.
    pub fn refresh(&mut self, check: Check) -> bool {
        if self.closed.is_none()
            && let Some(draft) = &mut self.draft
            && check != draft.check
        {
            draft.check = check;
            draft.conflicts_answered = false;
            if self.review.as_ref().is_some_and(|r| r.verdict == "pass") {
                self.review = None;
            }
            self.revision += 1;
            return true;
        }
        false
    }

    pub fn close(&mut self, end: Stage) -> Result<()> {
        ensure!(self.closed.is_none(), "session is closed");
        ensure!(
            matches!(end, Stage::Stale | Stage::Cancelled | Stage::Rejected),
            "invalid decision"
        );
        self.closed = Some(end);
        Ok(())
    }

    pub fn accept(&mut self, token: &str, apply: impl FnOnce(&Draft) -> Result<()>) -> Result<()> {
        ensure!(
            self.stage() == Stage::Decide && token == self.token()?,
            "not ready or stale acceptance; resume and inspect the exact reviewed draft"
        );
        apply(self.draft.as_ref().unwrap())?;
        self.closed = Some(Stage::Accepted);
        Ok(())
    }
}
