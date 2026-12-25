//! Questions put to the person, which block a turn until they are answered.

use crate::error as err;
use crate::session::Session;
use crate::{Answer, Engine, Error, Event, Question, QuestionOption, TurnState};
use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, PoisonError};
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

/// Past these the card stops being a choice.
const MAX_OPTIONS: usize = 4;
const MAX_QUESTIONS: usize = 5;

struct Open {
    question: Question,
    answer: oneshot::Sender<Answer>,
}

/// The questions waiting for an answer, by id.
#[derive(Default)]
pub(crate) struct Asker(Mutex<HashMap<String, Open>>);

impl Asker {
    fn open(&self) -> MutexGuard<'_, HashMap<String, Open>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Settles an open question. An unknown id is what a second click on the
    /// card produces.
    pub fn answer(&self, id: &str, answer: Answer) -> Result<(), Error> {
        let open = self.open().remove(id).ok_or_else(err::no_question)?;
        let _ = open.answer.send(answer);
        Ok(())
    }

    pub fn lookup(&self, id: &str) -> Option<Question> {
        self.open().get(id).map(|o| o.question.clone())
    }

    /// The question a session waits on. A turn asks one at a time.
    pub fn pending(&self, session: &str) -> Option<Question> {
        let open = self.open();
        let found = open.values().find(|o| o.question.session == session);
        found.map(|o| o.question.clone())
    }

    pub fn cancel_session(&self, session: &str) {
        self.open().retain(|_, o| o.question.session != session);
    }
}

fn new_question_id() -> String {
    format!("ask_{}", gostd::base32_id::<8>(12))
}

tools::args! {
    pub struct OptionArg("struct { Label string \"json:\\\"label\\\"\"; Description string \"json:\\\"description\\\"\" }") {
        pub label: String => "label",
        pub description: String => "description",
    }
    pub struct QuestionArg("struct { Question string \"json:\\\"question\\\"\"; Options []struct { Label string \"json:\\\"label\\\"\"; Description string \"json:\\\"description\\\"\" } \"json:\\\"options\\\"\"; Multi bool \"json:\\\"multi_select\\\"\" }") {
        pub question: String => "question",
        pub options: Vec<OptionArg> => "options",
        pub multi: bool => "multi_select",
    }
    pub struct AskArgs("struct { Questions []struct { Question string \"json:\\\"question\\\"\"; Options []struct { Label string \"json:\\\"label\\\"\"; Description string \"json:\\\"description\\\"\" } \"json:\\\"options\\\"\"; Multi bool \"json:\\\"multi_select\\\"\" } \"json:\\\"questions\\\"\" }") {
        pub questions: Vec<QuestionArg> => "questions",
    }
}

fn parse_questions(raw: &str) -> Result<Vec<Question>, String> {
    let args: AskArgs = tools::args::decode("ask_user_question", raw)?;
    let count = args.questions.len();
    if count == 0 {
        return Err("ask_user_question: give one to five questions".into());
    }
    if count > MAX_QUESTIONS {
        return Err(format!(
            "ask_user_question: {count} questions, give at most {MAX_QUESTIONS}"
        ));
    }
    let mut out = Vec::with_capacity(count);
    for (i, asked) in args.questions.into_iter().enumerate() {
        let text = gostd::trim(&asked.question).to_owned();
        if text.is_empty() {
            return Err("ask_user_question: question is empty, say what is being asked".into());
        }
        let options: Vec<QuestionOption> = asked
            .options
            .iter()
            .filter(|o| !gostd::trim(&o.label).is_empty())
            .map(|o| QuestionOption {
                label: gostd::trim(&o.label).to_owned(),
                description: gostd::trim(&o.description).to_owned(),
            })
            .collect();
        if options.len() < 2 {
            return Err("ask_user_question: give two to four options, each with a label".into());
        }
        if options.len() > MAX_OPTIONS {
            return Err(format!(
                "ask_user_question: {} options, give at most {MAX_OPTIONS}",
                options.len()
            ));
        }
        out.push(Question {
            id: String::new(),
            session: String::new(),
            call_id: String::new(),
            index: i as i64,
            question: text,
            options,
            multi_select: asked.multi,
        });
    }
    Ok(out)
}

/// The answer as the model is handed it. A typed answer is the user's own words.
fn render_answer(q: &Question, answer: &Answer) -> String {
    let labels: Vec<&str> = answer
        .options
        .iter()
        .filter_map(|&i| q.options.get(usize::try_from(i).ok()?))
        .map(|o| o.label.as_str())
        .collect();
    let labels = labels.join(", ");
    let text = gostd::trim(&answer.text);
    match (labels.is_empty(), text.is_empty()) {
        (false, false) => format!("{labels}: {text}"),
        (false, true) => labels,
        (true, false) => text.to_owned(),
        (true, true) => "no answer".into(),
    }
}

fn render_answers(questions: &[Question], answers: &[Answer]) -> String {
    if let ([question], [answer]) = (questions, answers) {
        return render_answer(question, answer);
    }
    let lines: Vec<String> = questions
        .iter()
        .zip(answers)
        .enumerate()
        .map(|(i, (q, a))| format!("{}. {} {}", i + 1, q.question, render_answer(q, a)))
        .collect();
    lines.join("\n")
}

impl Engine {
    /// Puts choices to the person one at a time and blocks until each is
    /// answered. The answers are the tool result.
    pub(crate) fn ask_question(
        &self,
        cancel: &CancellationToken,
        s: &Session,
        call: &llm::ToolCall,
    ) -> Result<tools::Outcome, String> {
        let questions = parse_questions(&call.function.arguments)?;
        let mut answers = Vec::with_capacity(questions.len());
        for q in &questions {
            let mut q = q.clone();
            q.id = new_question_id();
            q.session = s.id.clone();
            q.call_id = call.id.clone();
            let draw = Event::new("question")
                .field("id", &q.call_id)
                .field("ask", &q.id)
                .field("index", &q.index);
            let Some(answer) = self.wait_on(cancel, s, q, draw) else {
                return Ok(said(prompts::no_answer()));
            };
            answers.push(answer);
        }
        Ok(said(&render_answers(&questions, &answers)))
    }

    /// Blocks on a card the person has to answer, with the session deciding
    /// meanwhile. None says the turn was stopped.
    pub(crate) fn wait_on(
        &self,
        cancel: &CancellationToken,
        s: &Session,
        question: Question,
        draw: Event,
    ) -> Option<Answer> {
        self.set_state(s, TurnState::Deciding);
        let id = question.id.clone();
        let (answer, answered) = oneshot::channel();
        // Registered before it is drawn, so it cannot be answered too soon.
        self.asks
            .open()
            .insert(id.clone(), Open { question, answer });
        self.publish(&s.id, draw);
        let got = self.handle.block_on(async {
            tokio::select! {
                biased;
                () = cancel.cancelled() => None,
                answer = answered => answer.ok(),
            }
        });
        if got.is_none() {
            self.asks.open().remove(&id);
        }
        self.set_state(s, TurnState::Executing);
        got
    }

    /// Puts a plan card up, approve or keep planning.
    pub(crate) fn plan_question(&self, s: &Session, call: &str, title: &str) -> (Question, Event) {
        let option = |label: &str| QuestionOption {
            label: label.into(),
            description: String::new(),
        };
        let q = Question {
            id: new_question_id(),
            session: s.id.clone(),
            call_id: call.to_owned(),
            index: 0,
            question: title.to_owned(),
            options: vec![option("Approve and execute"), option("Keep planning")],
            multi_select: false,
        };
        let draw = Event::new("question")
            .field("id", &q.call_id)
            .field("ask", &q.id);
        (q, draw)
    }
}

/// A tool result that is text alone.
pub(crate) fn said(output: &str) -> tools::Outcome {
    tools::Outcome {
        output: output.to_owned(),
        ..tools::Outcome::default()
    }
}
