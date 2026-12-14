//! Local suggestions for authored skills. No assistant, network or prompt evaluation.
//! Prefer the skill's advertised purpose. Prose alone can only suggest a review.
use clap::ValueEnum;
use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum Route {
    Chat,
    Mail,
    Reply,
    Review,
    Job,
    Download,
    Turn,
    Delivery,
    Handoff,
}

impl Route {
    pub fn tag(self) -> &'static str {
        match self {
            Self::Chat => "chat",
            Self::Mail => "mail",
            Self::Reply => "reply",
            Self::Review => "review",
            Self::Job => "job",
            Self::Download => "download",
            Self::Turn => "turn",
            Self::Delivery => "delivery",
            Self::Handoff => "handoff",
        }
    }
    /// Recognize the precise original guidance during an opt-in upgrade.
    /// A user edit, even inside an older block, is never auto-replaced.
    pub fn previous(self, it: bool) -> Option<String> {
        let body = match (self, it) {
            (Self::Chat, false) => {
                "For a reply that can unblock the task, verify the synced Beeper account, room and sender. Include WhatsApp or Instagram only when that conversation syncs. Before an authorized send, mark the cursor. After confirming delivery, check for immediate replies and use `--after`. Check unsynced requests separately."
            }
            (Self::Chat, true) => {
                "Per una risposta che sblocca il lavoro verifica account, chat e mittente su Beeper. WhatsApp e Instagram valgono solo per conversazioni sincronizzate. Prima di un invio autorizzato salva il cursore. Dopo la conferma controlla le risposte immediate e usa `--after`. Verifica a parte le richieste non sincronizzate."
            }
            (Self::Mail, false) => {
                "For an expected reply in synced Apple Mail, verify the account, receiving folders and correspondent or thread. Mark the cursor before an authorized send. After confirming the send, check for immediate replies and register `mail` or `mail-set` with `--after`. Ignore automatic receipts unless requested."
            }
            (Self::Mail, true) => {
                "Per una risposta attesa in Apple Mail verifica account, cartelle di arrivo e mittente o conversazione. Salva il cursore prima di un invio autorizzato. Dopo la conferma controlla le risposte immediate e usa `mail` o `mail-set` con `--after`. Ignora le ricevute automatiche se non richieste."
            }
            (Self::Job, false) => {
                "For a long build, render or background job, arm `signal` before starting. Persist the real outcome, then `emit --ending` on success, failure or interruption. For existing work consider `process` or a final `artifact`. Verify exit status and output. Keep timeouts, progress guards and GPU cleanup. Skip short synchronous work."
            }
            (Self::Job, true) => {
                "Per build, render o lavori lunghi registra `signal` prima di avviare. Salva l’esito reale e usa `emit --ending` anche in caso di errore o interruzione. Per lavori già avviati valuta `process` o un `artifact` finale. Verifica esito e file. Conserva limiti, controlli di avanzamento e spegnimento della GPU. Escludi i comandi sincroni brevi."
            }
            (Self::Download, false) => {
                "For a pending download or export, watch the known final path with `artifact`. Use a trusted byte count or SHA-256 when available. Confirm the actual contents before closing. A stable file may still be partial. For a remote queue without a local file, require a reliable completion source."
            }
            (Self::Download, true) => {
                "Per uno scaricamento o un’esportazione in corso usa `artifact` sul percorso finale noto. Se disponibili, specifica byte o SHA-256 attendibili. Controlla il contenuto prima di chiudere. Un file stabile può essere parziale. Per una coda remota senza file locale serve una fonte di completamento affidabile."
            }
            _ => return None,
        };
        Some(Self::render(it, body))
    }
    pub fn advice(self, it: bool) -> String {
        let body = match (self, it) {
            (Self::Handoff, false) => {
                "Leave manual login, CAPTCHA and email confirmation to the person. Before asking, use `handoff-check` and a one-shot `handoff` only with a known origin and a new public control in the original tab. Respect browser takeover. On return use `handoff-verify` and check the account and task on the official site. Never collect codes or credentials. For a later decision use a reliable notice instead."
            }
            (Self::Handoff, true) => {
                "Lascia alla persona login manuale, CAPTCHA e conferma email. Prima di avvisarla usa `handoff-check` e un solo `handoff` se conosci origine e nuovo controllo pubblico nella scheda iniziale. Rispetta la presa di controllo del browser. Al rientro usa `handoff-verify` e verifica account e pratica sul sito ufficiale. Non raccogliere codici o credenziali. Per una decisione successiva usa un avviso affidabile."
            }
            (Self::Chat, false) => {
                "Verify the account and sender. Use `whatsapp` for a direct Mac chat or `beeper` for a synced room. Mark before an authorized send, confirm delivery, check immediate replies and use `--after`. Instagram web and Telegram app counters or `app-alert` only prompt review. Verify the actual conversation and check separate request queues."
            }
            (Self::Chat, true) => {
                "Verifica account e mittente. Usa `whatsapp` per una chat diretta su Mac o `beeper` per una chat sincronizzata. Salva il cursore prima di un invio autorizzato, conferma l’invio, controlla le risposte immediate e usa `--after`. I contatori di Instagram web e Telegram o `app-alert` indicano solo quando ricontrollare. Verifica chat e richieste separate."
            }
            (Self::Mail, false) => {
                "For an expected reply in Apple Mail, including a synced Exchange mailbox, verify the account, folders and sender or thread. Mark before an authorized send, confirm delivery, check immediate replies and use `mail` or `mail-set` with `--after`. Outlook app alerts only prompt review. Ignore routine receipts unless requested."
            }
            (Self::Mail, true) => {
                "In Apple Mail, anche con Exchange sincronizzato, verifica account, cartelle e mittente o conversazione. Salva il cursore prima di un invio autorizzato, conferma l’invio, controlla le risposte immediate e usa `mail` o `mail-set` con `--after`. Un avviso di Outlook richiede verifica. Ignora le ricevute automatiche se non richieste."
            }
            (Self::Reply, false) => {
                "For a concrete expected reply use a verified synced conversation or mailbox. Mark each relevant cursor before any authorized send, confirm delivery, check for immediate replies and use `--after`. For alternatives use `await-set --mode any` with one caller. Close redundant waits once resolved."
            }
            (Self::Reply, true) => {
                "Per una risposta concreta usa la chat o casella sincronizzata e verificata. Prima di un invio autorizzato salva i cursori pertinenti, poi conferma l’invio, controlla le risposte immediate e usa `--after`. Per canali alternativi usa `await-set --mode any` con un solo chiamante. Chiudi le attese superflue quando hai la risposta."
            }
            (Self::Review, false) => {
                "For a pending decision, first check the official service. If it sends a reliable notice, limit `mail` to the verified inbox, sender and case, or use a trusted completion signal. An alert only prompts a fresh check of the official result. Never infer approval from receipt or silence. A web page alone has no event source here."
            }
            (Self::Review, true) => {
                "Per una pratica in esame controlla prima il servizio ufficiale. Se invia un avviso affidabile, limita `mail` a cartella, mittente e pratica verificati, oppure usa un segnale di fine attendibile. L’avviso serve a ricontrollare lo stato ufficiale. Ricezione e silenzio non provano l’approvazione. Una pagina web da sola non emette eventi locali."
            }
            (Self::Job, false) => {
                "For a long build, render or background job, arm `signal` first. Persist the outcome, then report `emit --exit-code` or a verified `--ending`. For running work consider `process` or `artifact`. Check the real result. Preserve timeouts, progress guards and GPU cleanup. Skip short synchronous commands."
            }
            (Self::Job, true) => {
                "Per build, render o lavori lunghi registra prima `signal`. Salva il risultato e usa `emit --exit-code` o un `--ending` verificato. Per lavori già avviati valuta `process` o `artifact`. Verifica l’esito reale. Mantieni scadenze, controlli di avanzamento e rilascio della GPU. Escludi i comandi sincroni brevi."
            }
            (Self::Download, false) => {
                "For a download or export, choose `artifact` for an exact final path, with a trusted size or SHA-256 when possible. For a variable filename use `arrival` in a dedicated folder with a narrow selector. Check the contents. A stable file may still be incomplete. A remote job needs its own reliable completion event."
            }
            (Self::Download, true) => {
                "Per download o esportazioni usa `artifact` sul percorso finale noto, con byte o SHA-256 affidabili quando possibile. Con nome variabile usa `arrival` in una cartella dedicata con filtro preciso. Verifica il contenuto. Un file stabile può essere parziale. Per un lavoro remoto serve un evento di fine attendibile."
            }
            (Self::Turn, false) => {
                "For an authorized task already running in another supported local session, bind `turn` to the exact client and session. Check the final state and actual output, including failures or interruptions. Keep native completion notifications if sufficient. Never start another agent or send instructions to create a trigger."
            }
            (Self::Turn, true) => {
                "Per un incarico autorizzato già in corso in un’altra sessione locale supportata associa `turn` al client e alla sessione esatti. Verifica stato finale e risultato, inclusi errori o interruzioni. Conserva le notifiche native se bastano. Non avviare un agente o un invio per creare il segnale."
            }
            (Self::Delivery, false) => {
                "For an awaited deliverable, use `artifact` for its stable final path or `signal` for a controlled producer. If a person must send it, mark the verified synced conversation or mailbox before any authorized request. Confirm the send, catch up with `--after` and check the actual attachment or independent approval."
            }
            (Self::Delivery, true) => {
                "Per una consegna attesa usa `artifact` sul percorso finale stabile o `signal` per un produttore controllato. Se deve rispondere qualcuno, salva prima il cursore della chat o casella sincronizzata corretta. Dopo una richiesta autorizzata e verificata usa `--after`, poi controlla l’allegato o l’approvazione effettiva."
            }
        };
        Self::render(it, body)
    }
    fn render(it: bool, body: &str) -> String {
        if it {
            format!(
                "**Attese su evento.** Su macOS, se l’attesa è autorizzata e la fonte è affidabile, consulta la skill `agent-wake` nella sessione di origine. {body} Verifica la registrazione, evita timer duplicati, rispetta orari e permessi. Ricontrolla alla fonte e chiudi la generazione al risultato."
            )
        } else {
            format!(
                "**Event waits.** On macOS, for an authorized wait with a reliable source, consult the `agent-wake` skill in the original session. {body} Verify registration, avoid duplicate timers and preserve schedules and permissions. Recheck the source and close the generation when the goal is met."
            )
        }
    }
}

fn words(input: &str) -> String {
    let s = input.to_lowercase();
    let normalized = s
        .split(|v: char| !v.is_alphanumeric())
        .filter(|v| !v.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    format!(" {normalized} ")
}
fn contains(s: &str, phrases: &[&str]) -> bool {
    phrases.iter().any(|p| s.contains(&format!(" {p} ")))
}
pub fn language(header: &str, body: &str) -> bool {
    let text = words(&format!(
        "{} {}",
        header,
        body.chars().take(900).collect::<String>()
    ));
    [
        "per",
        "nella",
        "risposta",
        "risposte",
        "messaggi",
        "avviso",
        "mittente",
        "creare",
        "progetta",
        "progettare",
        "modelli",
        "stampa",
        "verificare",
        "questa",
        "dello",
        "utente",
        "invio",
        "risultato",
        "cliente",
        "attesa",
        "lavoro",
        "elenco",
        "della",
        "delle",
        "gli",
        "quando",
        "una",
        "con",
        "prima",
        "il",
        "anche",
        "richiesta",
        "usa",
    ]
    .iter()
    .filter(|p| contains(&text, &[**p]))
    .count()
        >= 3
}
#[derive(Debug)]
pub struct Proposal {
    pub route: Option<Route>,
    pub default: bool,
    pub reason: &'static str,
}
impl Proposal {
    fn new(route: Route, default: bool, reason: &'static str) -> Self {
        Self {
            route: Some(route),
            default,
            reason,
        }
    }
    fn skip(reason: &'static str) -> Self {
        Self {
            route: None,
            default: false,
            reason,
        }
    }
}

// A narrow parser for ordinary Agent Skills frontmatter, not a YAML interpreter.
// Do not inspect free-form metadata, allowed tools or supporting documents.
pub fn description(header: &str) -> String {
    let mut out = String::new();
    let mut continuation = false;
    for line in header.lines() {
        if let Some(value) = line.strip_prefix("description:") {
            out.push_str(value);
            continuation = true;
        } else if continuation {
            if !line.starts_with([' ', '\t']) {
                break;
            }
            out.push(' ');
            out.push_str(line.trim());
        }
    }
    out
}

fn match_route(purpose: &str) -> Proposal {
    // Phrases are matched as whole normalized words, so "mail" cannot hit "thumbnail".
    let any = |phrases: &str| {
        phrases
            .split('|')
            .any(|p| purpose.contains(&format!(" {p} ")))
    };
    let chat = any(
        "beeper|whatsapp|telegram|instagram dm|instagram dms|direct messages|messaggi diretti|chat replies|instagram messages|messaggi instagram",
    );
    let mail = any("mail|email|emails|e mail|posta|mailbox|inbox|casella|outlook|gmail");
    let waiting = any(
        "wait for|wait until|waiting for|waiting until|watch for|await|pending|monitor|monitora|in attesa|attesa|attendi|in arrivo|async|asynchronous|asincrono|asincrona|completion|ricevere|attendere|alert|notifica|notify|avviso",
    );
    let reply = any(
        "reply|replies|follow up|respond|risposta|risposte|rispondere|followup|inbound|incoming|customer support|arrivo",
    );
    let sending = any("message|messages|messaging|messaggi|messaggio")
        && any("invia|inviare|invio|send|read and send");
    let delivery = any(
        "delivery|deliverable|file ready|deliverables|attachment|allegato|consegna|ricevuta|documenti|boarding pass|carta d imbarco|fattura",
    );
    let identity = any(
        "identity verification|id verification|verification of my id|verification of identity|verification of my identity|verification of your identity|verifica identità|verifica della mia identità|verifica dell identità|pending review|pending approval|kyc|identity review|identity validation|verifica dell id|pratica in esame|verifica in corso",
    );
    let decision = any(
        "verification status|verify identity|identity check|verifica documenti|approval status|approvazione|application status|payment confirmation|conferma di pagamento|esito pratica|stato pratica|post payment verification",
    );
    let payment = any("post payment verification|payment confirmation|conferma di pagamento");
    if payment {
        return Proposal::new(
            Route::Review,
            waiting,
            "A notification can prompt verification in the payment system",
        );
    }
    if identity || decision {
        return Proposal::new(
            Route::Review,
            waiting || mail || any("decision|approval decision|decisione|esito"),
            "Check the official decision after a scoped notification",
        );
    }
    // An "agent" could be a person. For less direct wording require both
    // a pending handoff and a reference to a turn or a subagent's run.
    let handoff = waiting
        && ((any("agent|agents|subagent|subagents|agente|agenti|sottoagente")
            && any(
                "finish a turn|finish its turn|finish the turn|finish their turn|completes its turn|completes the turn|end of the turn|finisca il turno|concluda il turno|termine del turno|fine del turno|completi il turno",
            ))
            || any(
                "subagent completes its run|subagent finishes its run|subagent to finish|subagent to complete|sub agent to finish|sub agent to complete",
            ));
    if handoff
        || any(
            "agent turn|agent turns|agent completion|agents finish|agent handoff|subagent completion|turno di un agente|fine turno|turni di agenti|risultato dell agente|agente termina|agent finishes|wait for a subagent",
        )
    {
        return Proposal::new(
            Route::Turn,
            true,
            "A supported local session may produce a final turn",
        );
    }
    if !chat
        && !mail
        && any(
            "wait for approval|waiting for approval|wait for a reply|wait for replies|await a reply|await replies|await a response|waiting for a reply|attendere una risposta|attesa di una risposta|attendi una risposta|attesa di risposte|follow up on replies",
        )
    {
        return Proposal::new(
            Route::Reply,
            true,
            "Check whether the reply arrives on a synced channel",
        );
    }
    if (chat || mail)
        && (reply
            || waiting
            || sending
            || any("send email|send emails|invia email|inviare email|invia messaggi"))
    {
        return Proposal::new(
            if chat && mail {
                Route::Reply
            } else if chat {
                Route::Chat
            } else {
                Route::Mail
            },
            true,
            "A specific incoming response can unblock work",
        );
    }
    if delivery && (waiting || mail || chat) {
        return Proposal::new(
            Route::Delivery,
            false,
            "Confirm the exact deliverable and its source",
        );
    }
    let job = any(
        "engineering master|background jobs|background job|background tasks|long running jobs|long running builds|long running tests|deployments|ci pipeline|ci pipelines|ci cd|build pipeline|batch job|batch jobs|long builds|lavori lunghi|lavori asincroni|lavori in background|esecuzioni asincrone|render video|video rendering|render farm|blender|video export|rendering video|gpu jobs|training jobs|google flow video|remotion|photogrammetry|fotogrammetria",
    ) || (any("render|rendering|renders|renderizza|esportazione|export")
        && any("video|videos|clip|film|filmati|montaggio|3d|animation|animazione|timeline|colab"))
        || (waiting
            && any(
                "deployment|pipeline|ci run|ci runs|render job|remote job|build|builds|training run|test suite|colab job|job finish|job complete|fine build",
            ));
    if job {
        return Proposal::new(
            Route::Job,
            true,
            "A long-running producer can report completion or failure",
        );
    }
    if any(
        "download|downloads|downloaded|export|exports|scaricare|scaricamento|scarichi|esportazione|esportazioni|file transfer",
    ) {
        return Proposal::new(
            Route::Download,
            waiting || any("download manager|download monitor|export queue|scarichi|file transfer"),
            "A known final file can be checked for stability",
        );
    }
    if chat || mail {
        return Proposal::new(
            if chat { Route::Chat } else { Route::Mail },
            false,
            "Verify that this workflow actually waits for a reply",
        );
    }
    Proposal::skip("No supported asynchronous outcome identified")
}

pub fn classify(id: &str, header: &str, body: &str) -> Proposal {
    let primary = words(&format!("{} {}", id, description(header)));
    let has = |phrases: &str| {
        phrases
            .split('|')
            .any(|p| primary.contains(&format!(" {p} ")))
    };
    if has(
        "draft only|drafting only|only draft|sola bozza|solo bozze|solo bozza|do not send|never send|do not monitor|no monitoring|senza inviare|never monitor|senza invio|non inviare|non monitorare|read only|sola lettura|writing style|copywriting|examples only|watchdog|synchronous only|calendar reminder|daily report|weekly report|scheduled|every day|ogni giorno|giornaliero|settimanale|ricorrente|daily digest|reminder|promemoria|cron schedule|summarize email|translate email|write drafts|non attendere|no waiting|never wait|do not wait",
    ) {
        return Proposal::skip(
            "Preserve drafting, read-only work, fixed schedules and explicit limits",
        );
    }
    if has(
        "one time password|two factor|otp|verification code|password|authenticator|codice di accesso|access code|2fa|solve captcha|risolvi captcha|risolvere captcha|automatic login|login automatico",
    ) {
        return Proposal::skip("Keep credentials and challenge handling outside the event source");
    }
    // Only the skill's declared purpose can explicitly ask for a manual return.
    // A generic login helper (or a CAPTCHA mentioned in an example) is not enough.
    let mut p = if has(
        "wait for manual login|wait for the user to sign in|wait for the user to log in|resume after manual sign in|resume after manual login|resume after human verification|resume after the user verifies their email|wait for manual captcha completion|attendi il login manuale|attendere il login manuale|riprendi dopo il login manuale|riprendi dopo la verifica manuale|attendi la conferma manuale dell email|attendi che l utente acceda",
    ) {
        Proposal::new(
            Route::Handoff,
            true,
            "A human step can end at a known public control in the original tab",
        )
    } else if has("authentication|captcha|login|sign in|log in") {
        return Proposal::skip("Keep ordinary authentication within its own flow");
    } else {
        match_route(&primary)
    };
    if p.route.is_none() {
        // A phrase in an example cannot opt a skill in. Only pair evidence in
        // the same prose line, and never treat a fenced code sample as policy.
        let mut fence = false;
        for line in body.lines() {
            if line.trim_start().starts_with("```") || line.trim_start().starts_with("~~~") {
                fence = !fence;
                continue;
            }
            if fence || line.len() > 2048 || line.trim_start().starts_with("<!--") {
                continue;
            }
            let intent = words(line);
            if contains(
                &intent,
                &[
                    "wait for",
                    "wait until",
                    "await",
                    "watch for",
                    "waiting for",
                    "attendere",
                    "in attesa",
                    "attesa di",
                    "attendi",
                    "background job",
                    "pending approval",
                    "in arrivo",
                    "completamento",
                    "monitora",
                    "attendere una risposta",
                ],
            ) {
                let found = match_route(&intent);
                if found.route.is_some() {
                    p = found;
                    p.default = false;
                    break;
                }
            }
        }
    }
    if has(
        "style|tone|stile|tono|reference|documentation|guide|templates|checklist|tutorial|how to|documentazione|esempi|router|draft|drafts|drafting|bozze|bozza|translating|translate|tradurre|summary|summarize|mockup|example|example only",
    ) || contains(
        &words(body),
        &[
            "never monitor",
            "do not monitor",
            "do not watch",
            "no background monitoring",
            "non monitorare",
            "non avviare monitoraggi",
            "non attivare monitoraggi",
            "non attendere",
            "non usare monitoraggi",
            "no monitoring",
        ],
    ) {
        p.default = false
    }
    p
}
