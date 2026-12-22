//! Codex events carry no source text and never fall back to a chat prompt.
use crate::{codex_rpc::Rpc, *};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

#[path = "codex_background.rs"]
mod background;
pub(super) use background::{
    Delivery, deliver_report, delivery, outbox, pending_reports, publishing, queued_reports,
    read_reports, receive_report,
};

#[path = "codex_foreground.rs"]
mod foreground;
pub(super) use foreground::{acknowledge, deliver as deliver_foreground, wait};

const SKILL: &str = "agent-wake";
const MARKER: &str = "<!-- agent-wake:skill-event-v1 -->";

pub(super) fn skill_path(home: &Path) -> Result<PathBuf> {
    for root in [".agents", ".codex"] {
        let path = home.join(root).join("skills/agent-wake/SKILL.md");
        let Ok(meta) = path.metadata() else { continue };
        if meta.is_file()
            && meta.uid() == unsafe { libc::geteuid() }
            && meta.nlink() == 1
            && meta.len() <= 65_536
            && meta.mode() & 0o022 == 0
            && fs::read_to_string(&path)?.contains(MARKER)
        {
            return Ok(path);
        }
    }
    bail!("install the Agent Wake skill for occupied Codex sessions")
}

// An opaque correlation ID, never a secret or an authorization credential.
// A late queue item cannot consume a new event in the same conversation.
fn ticket(job: &Job) -> String {
    event_id(&job.session, &job.id, job.generation)
}

fn event_id(session: &str, id: &str, generation: u32) -> String {
    let digest = Sha256::digest(format!("agent-wake/v1/{session}/{id}/{generation}"));
    let mut bytes = [0u8; 16];
    bytes.copy_from_slice(&digest[..16]);
    uuid::Builder::from_custom_bytes(bytes)
        .into_uuid()
        .to_string()
}

fn event(job: &Job) -> String {
    if let Some(access) = job.access_event() {
        use agent_wake::web_badge::Access;
        let guidance = match access {
            Access::LoginRequired => {
                "Verifica se il sito chiede ancora di accedere. Riattiva questa generazione per il rientro e controlla che sia in attesa o già rientrata. Se serve ancora, chiedi una volta di accedere nella stessa finestra senza scrivere una conferma."
            }
            Access::InboxReturned => {
                "La casella è ricomparsa. Verifica account e novità anche già lette dall’ultimo riscontro, poi riattiva il contatore se il compito continua."
            }
            Access::SourceLost => {
                "Il lettore ha perso la finestra o il processo. Verifica la fonte e il promemoria privato. Se autorizzato, registra una nuova attesa sulla finestra verificata e chiudi il vecchio evento. Non riarmare il processo perso."
            }
            Access::WaitingForInbox => "Verifica lo stato di attesa senza ripetere l’avviso.",
        };
        return format!(
            "Agent Wake | {} | {}. Applica la skill agent-wake e controlla sessione, generazione, show e promemoria privato. {guidance} Nessuna credenziale, codice o nuova autorizzazione. Un evento di accesso non dimostra l’arrivo di messaggi.",
            job.id, job.generation
        );
    }
    if job.in_app_browser() {
        return format!(
            "Agent Wake | {} | {}. Rientro nel browser integrato della chat originale. Applica la skill agent-wake. Verifica sessione, generazione, show e handoff-verify. Ritrova la stessa scheda con gli strumenti del browser autorizzati e rispetta la restituzione del controllo. Verifica account ed esito. Nessuna credenziale, codice o nuova autorizzazione. Chiudi questa generazione senza riarmarla e riprendi il compito richiesto.",
            job.id, job.generation
        );
    }
    if matches!(job.source, Source::Handoff(_)) {
        return format!(
            "Agent Wake | {} | {}. Rientro da un passaggio manuale. Applica la skill agent-wake. Verifica sessione e generazione con show e handoff-verify. Controlla l’account e l’esito sul sito prima di proseguire. Non leggere credenziali o codici. Nessuna autorizzazione aggiuntiva. Chiudi questa generazione senza riarmarla.",
            job.id, job.generation
        );
    }
    format!(
        "Agent Wake | {} | {}. Evento locale in una chat ordinaria. Applica la skill agent-wake. Controlla in silenzio sessione, generazione, stato e fonte con agent-wake show e il promemoria privato. Nessuna autorizzazione aggiuntiva. Riattiva o chiudi solo questa generazione. Mostra solo il risultato utile richiesto. Nessun token di controllo heartbeat, aggiornamento di routine o conferma tecnica.",
        job.id, job.generation
    )
}
fn tool_request(job: &Job) -> Value {
    event_request(&job.session, "agent_wake", &event(job))
}
fn event_request(thread: &str, name: &str, output: &str) -> Value {
    json!({"method":"turn/start","id":3,"params":{
        "threadId":thread,"input":[],
        "toolOutput":{"name":name,"namespace":null,"output":output,"retain":false}
    }})
}

fn skill_input(path: &Path) -> Value {
    json!([{"type":"skill","name":SKILL,"path":path}])
}
fn skill_request(job: &Job, path: &Path) -> Value {
    json!({"method":"thread/queue/add","id":3,"params":{
        "threadId":job.session,"input":skill_input(path),"clientUserMessageId":ticket(job)
    }})
}

#[derive(Debug, PartialEq, Eq)]
enum Route {
    Tool,
    Skill,
}
fn route(response: &Value, session: &str) -> Result<Route> {
    let thread = &response["result"]["thread"];
    if response["error"].is_null() && thread["id"] == session && thread["status"]["type"] == "idle"
    {
        return Ok(Route::Tool);
    }
    if response.get("result").is_none()
        && response["error"]["message"] == format!("thread {session} already has an active writer")
    {
        return Ok(Route::Skill);
    }
    bail!("Codex thread not available")
}

fn queue_confirmed(msg: &Value, request: &Value) -> bool {
    let q = &msg["result"]["queuedSubmission"];
    msg["id"] == 3
        && msg["error"].is_null()
        && q["id"]
            .as_str()
            .is_some_and(|s| !s.is_empty() && s.len() <= 256)
        && q["clientUserMessageId"] == request["params"]["clientUserMessageId"]
        && q["input"] == request["params"]["input"]
}

#[derive(Default)]
struct Receipt {
    turn: Option<String>,
    tool: bool,
    answer: Option<String>,
}
impl Receipt {
    fn observe(&mut self, msg: &Value, job: &Job) -> Result<bool> {
        self.observe_event(msg, &job.session, "agent_wake", &event(job))
    }

    fn observe_event(
        &mut self,
        msg: &Value,
        thread: &str,
        name: &str,
        expected: &str,
    ) -> Result<bool> {
        if msg["id"] == 3 {
            ensure!(
                self.turn.is_none() && msg["error"].is_null(),
                "turn rejected"
            );
            let turn = msg["result"]["turn"]["id"]
                .as_str()
                .filter(|s| !s.is_empty())
                .context("missing turn")?;
            self.turn = Some(turn.to_owned());
            return Ok(false);
        }
        let p = &msg["params"];
        if p["threadId"] != thread {
            return Ok(false);
        }
        let Some(id) = self.turn.as_deref() else {
            return Ok(false);
        };
        match msg["method"].as_str() {
            Some("item/completed") if p["turnId"] == id => {
                let item = &p["item"];
                match item["type"].as_str() {
                    Some("functionCallOutput")
                        if item["name"] == name
                            && item["namespace"].is_null()
                            && item["output"] == expected =>
                    {
                        self.tool = true
                    }
                    Some("agentMessage") if item["phase"] != "commentary" => {
                        self.answer = item["text"].as_str().map(str::to_owned);
                    }
                    Some("userMessage") => bail!("unexpected user input"),
                    _ => (),
                }
            }
            Some("turn/completed") if p["turn"]["id"] == id => {
                ensure!(
                    self.tool && p["turn"]["status"] == "completed" && p["turn"]["error"].is_null(),
                    "unverified Codex completion"
                );
                return Ok(true);
            }
            _ => (),
        }
        Ok(false)
    }
}

// A handler may rearm from inside its own turn, replacing the observer
// before that observer releases the Codex thread. Only the writer we start
// must drain. A persistent external writer can still receive a skill item.
// Never unlink the lock on release: another process may be waiting on its
// inode. Keep this gate separate from state.lock so the handler can rearm.
// Always use nonblocking try_lock so contended workers stay interruptible by
// graceful SIGTERM deferral, job deadlines and turn budgets.
fn writer_gate(store: &Store, job: &Job) -> Result<Option<store::Guard>> {
    let digest = hex::encode(Sha256::digest(uuid(&job.session)?.as_bytes()));
    store.try_lock(&format!("codex-{digest}.lock"))
}

// Separate from the handler gate so a background fork cannot block publishing
// a finished report, while Direct delivery and outbox publication still
// serialize exclusive ownership of the original Codex thread across processes.
fn original_writer_gate(store: &Store, session: &str) -> Result<Option<store::Guard>> {
    let digest = hex::encode(Sha256::digest(uuid(session)?.as_bytes()));
    store.try_lock(&format!("codex-writer-{digest}.lock"))
}

fn current_dispatch(store: &Store, job: &Job) -> Result<()> {
    let _guard = store.lock("state.lock")?;
    ensure!(
        store.get(&job.id)? == *job && job.phase == Phase::Dispatching,
        "stale delivery"
    );
    Ok(())
}

#[derive(Debug, PartialEq, Eq)]
enum Prepared<T> {
    Ready(T),
    Retry,
    Defer,
    NeedsHost,
}

fn validate_codex_delivery(store: &Store, job: &Job) -> Prepared<()> {
    if current_dispatch(store, job).is_err()
        || dispatch::validate_codex_prereqs(&store.home, job).is_err()
    {
        return Prepared::NeedsHost;
    }
    match dispatch::codex_thread_active(&store.home, &job.session) {
        Ok(true) => Prepared::Ready(()),
        Ok(false) => Prepared::NeedsHost,
        Err(_) => Prepared::Retry,
    }
}

// Only initialize and resume in this step. A failure here can be recovered
// without replaying an event. Don't hold the state lock during an RPC.
fn prepare(store: &Store, job: &Job) -> Prepared<(Rpc, Route)> {
    prepare_with(
        store,
        job,
        || Rpc::open(&store.home, &job.cwd),
        listener::stopping,
    )
}

fn prepare_with(
    store: &Store,
    job: &Job,
    open: impl FnOnce() -> Result<Rpc>,
    mut stopping: impl FnMut() -> bool,
) -> Prepared<(Rpc, Route)> {
    if stopping() {
        return Prepared::Defer;
    }
    match validate_codex_delivery(store, job) {
        Prepared::Ready(()) => {}
        Prepared::Retry => return Prepared::Retry,
        Prepared::Defer => return Prepared::Defer,
        Prepared::NeedsHost => return Prepared::NeedsHost,
    }
    if stopping() {
        return Prepared::Defer;
    }
    let Ok(mut rpc) = open() else {
        return if stopping() {
            Prepared::Defer
        } else {
            Prepared::NeedsHost
        };
    };
    if stopping() {
        return Prepared::Defer;
    }
    let Ok(route) = resume(&mut rpc, job) else {
        return if stopping() {
            Prepared::Defer
        } else {
            Prepared::NeedsHost
        };
    };
    if stopping() {
        return Prepared::Defer;
    }
    match validate_codex_delivery(store, job) {
        Prepared::Ready(()) => Prepared::Ready((rpc, route)),
        Prepared::Retry => Prepared::Retry,
        Prepared::Defer => Prepared::Defer,
        Prepared::NeedsHost => Prepared::NeedsHost,
    }
}

fn resume(rpc: &mut Rpc, job: &Job) -> Result<Route> {
    resume_session(rpc, &job.session)
}

fn resume_session(rpc: &mut Rpc, session: &str) -> Result<Route> {
    rpc.write(
        &json!({"method":"thread/resume","id":2,"params":{"threadId":session,"excludeTurns":true}}),
    )?;
    route(&rpc.response(2)?, session)
}
// An ephemeral fork has a different browser context. This opt-in handoff
// needs the original idle thread. Never override local-only delivery.
fn destination(job: &Job, mode: Delivery) -> Option<Delivery> {
    if job.in_app_browser() {
        return (mode != Delivery::Local).then_some(Delivery::Direct);
    }
    Some(mode)
}

const MIN_TURN_BUDGET: Duration = Duration::from_secs(30);

fn has_turn_budget(end: Instant) -> bool {
    end.saturating_duration_since(Instant::now()) >= MIN_TURN_BUDGET
}

fn new_turn_watch(home: &Path, session: &str) -> Option<(agent_wake::turn::Turn, Cursor)> {
    let turn = agent_wake::turn::Turn {
        harness: agent_wake::turn::Harness::Codex,
        from_session: session.to_owned(),
        from_profile: None,
        transcript: None,
    };
    turn.snapshot(home).ok().map(|cursor| (turn, cursor))
}

fn observe_turn_watch(
    home: &Path,
    session: &str,
    turn_watch: &mut Option<(agent_wake::turn::Turn, Cursor)>,
    changes: &mut Events,
) -> bool {
    observe_turn_watch_with(home, session, turn_watch, changes, |turn, cursor| {
        turn.check(home, cursor)
    })
}

fn observe_turn_watch_with(
    home: &Path,
    session: &str,
    turn_watch: &mut Option<(agent_wake::turn::Turn, Cursor)>,
    changes: &mut Events,
    mut check: impl FnMut(&agent_wake::turn::Turn, &mut Cursor) -> Result<bool>,
) -> bool {
    let mut failed = false;
    let mut completed = false;
    if let Some((turn, cursor)) = turn_watch.as_mut() {
        if turn.subscribe(home, cursor, changes).is_ok() {
            loop {
                match check(turn, cursor) {
                    Ok(true) => completed = true,
                    Ok(false) => break,
                    Err(_) => {
                        failed = true;
                        break;
                    }
                }
            }
        } else {
            failed = true;
        }
    }
    if failed {
        *turn_watch = None;
        if let Some((turn, cursor)) = new_turn_watch(home, session)
            && turn.subscribe(home, &cursor, changes).is_ok()
        {
            *turn_watch = Some((turn, cursor));
        }
    }
    completed
}

#[derive(Debug, PartialEq, Eq)]
enum Attempt {
    Done(dispatch::Outcome),
    LockBusy,
    Retry,
}

pub(super) fn send(home: &Path, job: &Job) -> Result<dispatch::Outcome> {
    use dispatch::Outcome::{Defer, State};
    let store = Store::new(home.to_owned())?;
    let Ok(mode) = delivery(&store, None) else {
        return Ok(State(Phase::NeedsHost));
    };
    let start = Instant::now();
    let end = start + Duration::from_secs(900);
    let busy_until = start + Duration::from_secs(720);
    let mut delay = Duration::from_secs(2);
    let mut lock_delay = Duration::from_millis(200);
    let mut turn_watch: Option<(agent_wake::turn::Turn, Cursor)> = None;
    loop {
        if listener::stopping() {
            return Ok(Defer);
        }
        {
            let _guard = store.lock("state.lock")?;
            if store.get(&job.id).ok().as_ref() != Some(job) {
                return Ok(State(Phase::NeedsHost));
            }
        }
        if job.codex_idle_only
            && destination(job, mode) == Some(Delivery::Direct)
            && turn_watch.is_none()
        {
            turn_watch = new_turn_watch(&store.home, &job.session);
        }
        let step = match send_once(&store, job, end, mode)? {
            Attempt::Done(outcome) => return Ok(outcome),
            Attempt::LockBusy => {
                let wait = lock_delay;
                lock_delay = (lock_delay * 2).min(Duration::from_secs(1));
                wait
            }
            Attempt::Retry => {
                lock_delay = Duration::from_millis(200);
                let wait = delay;
                delay = (delay * 2).min(Duration::from_secs(30));
                wait
            }
        };
        if listener::stopping() {
            return Ok(Defer);
        }
        if job.until.is_some_and(|until| until <= now()) {
            return Ok(State(Phase::Expired));
        }
        let remaining = busy_until.saturating_duration_since(Instant::now());
        if remaining.is_zero() || !has_turn_budget(end) {
            return Ok(State(Phase::NeedsHost));
        }
        let until_watch_expires = job.until.map_or(remaining, |until| {
            Duration::from_secs(until.saturating_sub(now()).max(0) as u64)
        });
        let next_try = Instant::now() + step.min(remaining).min(until_watch_expires);
        // Retry delivery of the saved event. No source reads or queued prompts
        // occur here. The writer gate is free between attempts. Wake early when
        // the occupied Codex thread records a completed or aborted turn or the
        // listener requests a graceful shutdown.
        loop {
            let mut changes = Events::new()?;
            changes.cancellation(libc::SIGTERM)?;
            changes.cancellation(libc::SIGINT)?;
            let stop_rx = listener::stop_signal();
            if let Some(ref rx) = stop_rx {
                changes.readable(rx)?;
            }
            if listener::stopping() {
                return Ok(Defer);
            }
            if store.observed(&job.id, &mut changes).ok().as_ref() != Some(job) {
                return Ok(State(Phase::NeedsHost));
            }
            if observe_turn_watch(&store.home, &job.session, &mut turn_watch, &mut changes) {
                delay = Duration::from_secs(1);
                lock_delay = Duration::from_millis(200);
                break;
            }
            let wait = next_try.saturating_duration_since(Instant::now());
            if wait.is_zero() {
                break;
            }
            if !changes.wait(wait)? {
                break;
            }
            if listener::stopping() {
                return Ok(Defer);
            }
        }
    }
}

fn send_once(store: &Store, job: &Job, end: Instant, mode: Delivery) -> Result<Attempt> {
    use dispatch::Outcome::{CodexQueued, Defer, State};
    if foreground::deliver(store, job)? {
        return Ok(Attempt::Done(State(Phase::Matched)));
    }
    if listener::stopping() {
        return Ok(Attempt::Done(Defer));
    }
    // Declare this before the RPC. Reverse drop order guarantees EOF and
    // process exit before another local writer can resume this session.
    if job.until.is_some_and(|until| until <= now()) {
        return Ok(Attempt::Done(State(Phase::Expired)));
    }
    if !has_turn_budget(end) {
        return Ok(Attempt::Done(State(Phase::NeedsHost)));
    }
    if dispatch::validate_codex_prereqs(&store.home, job).is_err() {
        return Ok(Attempt::Done(State(Phase::NeedsHost)));
    }
    let _writer = match writer_gate(store, job) {
        Ok(Some(held)) => held,
        Ok(None) => return Ok(Attempt::LockBusy),
        Err(_) => return Ok(Attempt::Done(State(Phase::NeedsHost))),
    };
    if listener::stopping() {
        return Ok(Attempt::Done(Defer));
    }
    let Some(mode) = destination(job, mode) else {
        return Ok(Attempt::Done(State(Phase::NeedsHost)));
    };
    if mode != Delivery::Direct {
        return match background::send(store, job, end, mode)? {
            Some(outcome) => Ok(Attempt::Done(outcome)),
            None => Ok(Attempt::Retry),
        };
    }
    let _original = match original_writer_gate(store, &job.session) {
        Ok(Some(held)) => held,
        Ok(None) => return Ok(Attempt::LockBusy),
        Err(_) => return Ok(Attempt::Done(State(Phase::NeedsHost))),
    };
    if listener::stopping() {
        return Ok(Attempt::Done(Defer));
    }
    let (mut rpc, route) = if job.codex_idle_only {
        match validate_codex_delivery(store, job) {
            Prepared::Ready(()) => {}
            Prepared::Retry => return Ok(Attempt::Retry),
            Prepared::Defer => return Ok(Attempt::Done(Defer)),
            Prepared::NeedsHost => return Ok(Attempt::Done(State(Phase::NeedsHost))),
        }
        if !has_turn_budget(end) {
            return Ok(Attempt::Done(State(Phase::NeedsHost)));
        }
        if listener::stopping() {
            return Ok(Attempt::Done(Defer));
        }
        let Ok(mut rpc) = Rpc::open(&store.home, &job.cwd) else {
            return Ok(if listener::stopping() {
                Attempt::Done(Defer)
            } else {
                Attempt::Retry
            });
        };
        if listener::stopping() {
            return Ok(Attempt::Done(Defer));
        }
        // Check the queue before calling thread/resume so an idle-only wake
        // never briefly steals writer ownership while a user draft is queued,
        // and re-check after acquiring the writer to close any draft race.
        if !matches!(background::queue_empty(&mut rpc, 4, &job.session), Ok(true)) {
            return Ok(if listener::stopping() {
                Attempt::Done(Defer)
            } else {
                Attempt::Retry
            });
        }
        if listener::stopping() {
            return Ok(Attempt::Done(Defer));
        }
        let Ok(Route::Tool) = resume(&mut rpc, job) else {
            return Ok(if listener::stopping() {
                Attempt::Done(Defer)
            } else {
                Attempt::Retry
            });
        };
        if listener::stopping() {
            return Ok(Attempt::Done(Defer));
        }
        if !matches!(background::queue_empty(&mut rpc, 5, &job.session), Ok(true)) {
            return Ok(if listener::stopping() {
                Attempt::Done(Defer)
            } else {
                Attempt::Retry
            });
        }
        match validate_codex_delivery(store, job) {
            Prepared::Ready(()) => {}
            Prepared::Retry => return Ok(Attempt::Retry),
            Prepared::Defer => return Ok(Attempt::Done(Defer)),
            Prepared::NeedsHost => return Ok(Attempt::Done(State(Phase::NeedsHost))),
        }
        (rpc, Route::Tool)
    } else {
        match prepare(store, job) {
            Prepared::Ready(prepared) => prepared,
            Prepared::Retry => return Ok(Attempt::Retry),
            Prepared::Defer => return Ok(Attempt::Done(Defer)),
            Prepared::NeedsHost => return Ok(Attempt::Done(State(Phase::NeedsHost))),
        }
    };
    if job.until.is_some_and(|until| until <= now()) {
        return Ok(Attempt::Done(State(Phase::Expired)));
    }
    // A local consumer may have arrived during resume or writer contention.
    if foreground::deliver(store, job)? {
        return Ok(Attempt::Done(State(Phase::Matched)));
    }
    if listener::stopping() {
        return Ok(Attempt::Done(Defer));
    }
    let request = match route {
        Route::Skill if job.codex_idle_only => return Ok(Attempt::Retry),
        Route::Skill => {
            let Ok(path) = skill_path(&store.home) else {
                return Ok(Attempt::Done(State(Phase::NeedsHost)));
            };
            skill_request(job, &path)
        }
        Route::Tool => {
            if !has_turn_budget(end) {
                return Ok(Attempt::Done(State(Phase::NeedsHost)));
            }
            // A busy writer may have delayed the wake. A stale panel must
            // not start a new model turn even if the first read succeeded.
            if job.in_app_browser() {
                if job.verify_return().is_err() {
                    return Ok(Attempt::Done(if listener::stopping() {
                        Defer
                    } else {
                        State(Phase::Failed)
                    }));
                }
                if listener::stopping() {
                    return Ok(Attempt::Done(Defer));
                }
                if current_dispatch(store, job).is_err() {
                    return Ok(Attempt::Done(State(Phase::NeedsHost)));
                }
            }
            rpc.allow_turn(end);
            tool_request(job)
        }
    };
    if listener::stopping() {
        return Ok(Attempt::Done(Defer));
    }
    // Once bytes may have crossed the pipe, never send a fallback request
    // or abort the in-flight turn on a graceful stop signal.
    rpc.begin_submission();
    rpc.write(&request)?;
    if route == Route::Skill {
        let response = rpc.response(3)?;
        ensure!(
            queue_confirmed(&response, &request),
            "unverified Codex queue"
        );
        let id = response["result"]["queuedSubmission"]["id"]
            .as_str()
            .context("missing submission")?;
        return Ok(Attempt::Done(CodexQueued(id.to_owned())));
    }
    let mut receipt = Receipt::default();
    while !receipt.observe(&rpc.read()?, job)? {}
    Ok(Attempt::Done(State(Phase::Resumed)))
}

fn selected_ticket(turn: &Value, path: &Path) -> Result<String> {
    let mut messages = turn["items"]
        .as_array()
        .context("missing turn")?
        .iter()
        .filter(|item| item["type"] == "userMessage");
    let item = messages.next().context("not a skill invocation")?;
    ensure!(
        messages.next().is_none() && item["content"] == skill_input(path),
        "not a dedicated Agent Wake invocation"
    );
    Ok(item["clientId"]
        .as_str()
        .context("missing event ID")?
        .to_owned())
}
fn matches(job: &Job, session: &str, id: &str) -> bool {
    job.target == Target::Codex
        && job.session == session
        && matches!(job.phase, Phase::Queued | Phase::Dispatching)
        && job.until.is_none_or(|t| t > now())
        && ticket(job) == id
}

// Resolve a skill-only wake against its exact queue submission. The current
// session comes solely from the host, never from an external message body.
pub(super) fn current(store: &Store) -> Result<Job> {
    let session = std::env::var("CODEX_THREAD_ID").context("Codex session required")?;
    uuid(&session)?;
    if let Some(job) = background::current(store, &session)? {
        return Ok(job);
    }
    let mut rpc = Rpc::open(&store.home, &std::env::current_dir()?)?;
    rpc.write(&json!({"id":2,"method":"thread/turns/list","params":{
        "threadId":session,"limit":1,"sortDirection":"desc","itemsView":"summary"
    }}))?;
    let id = selected_ticket(
        &rpc.response(2)?["result"]["data"][0],
        &skill_path(&store.home)?,
    )?;
    let _guard = store.lock("state.lock")?;
    let mut matches = store
        .jobs(true)?
        .into_iter()
        .chain(store.jobs(false)?)
        .filter(|job| matches(job, &session, &id));
    let job = matches.next().context("stale or cancelled Codex event")?;
    ensure!(matches.next().is_none(), "ambiguous Codex event");
    Ok(job)
}

#[cfg(test)]
#[path = "codex_tests.rs"]
mod tests;
