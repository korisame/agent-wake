# Agent Wake 1.9.0

[English quick start](../README.md) · [Esempi](../docs/recipes.md) · [Client e MCP](../docs/clients.md) · [Sicurezza](../SECURITY.md) · [Dashboard](../docs/dashboard.md) · [Chat, Outlook ed Exchange](../docs/inboxes.md)

La [licenza Agent Wake 1.0](../LICENSE) permette anche l'uso commerciale. Chi ridistribuisce conserva la licenza, i crediti e indica le modifiche. Le condizioni vietano di richiedere brevetti o modelli di utilità sulla soluzione già descritta nella [pubblicazione tecnica](../docs/technical-disclosure.md). La sezione 3 distingue i miglioramenti realmente nuovi. Puoi [offrire un caffè all'autore su Ko-fi](https://ko-fi.com/shaungori) se lo desideri.

Agent Wake è una CLI Rust per macOS che riprende una sessione alla prima risposta pertinente o al completamento di un lavoro. Può anche sbloccare un processo che aspetta con `await`. Il percorso di ascolto locale usa kqueue e non richiede un server HTTP, token o chiamate periodiche a un modello. La ripresa di un assistente usa invece il suo client e il relativo account.

## Una prova senza installazione

Dalla directory `service/` del ramo principale compila la CLI. La prima prova attende 250 millisecondi di stabilità di un file locale già presente. Non serve un account.

```sh
cargo build --release --locked
aw="${CARGO_TARGET_DIR:-target}/release/agent-wake"
"$aw" listen --timeout 10 artifact Cargo.lock --existing --quiet-ms 250
```

Con `listen` il processo termina al primo riscontro. Non salva l’attesa e non crea un servizio. `--timeout 0` verifica solo accesso e valore iniziale. Un’attesa scaduta restituisce 124. Usa `watch` per riprendere dopo la chiusura del terminale o consegnare l’evento a una sessione.

## Installazione

Scompatta il pacchetto sorgente e apri la cartella `service`. Servono una sessione grafica macOS, gli strumenti da riga di comando di Xcode (incluso Swift per il lettore facoltativo), Rust 1.90 o successivo con rustfmt e Clippy. Se mancano sia `/usr/bin/timeout` sia una versione compatibile di GNU coreutils, la compilazione include un piccolo eseguibile Rust per limitare la durata dei comandi. Non serve installare Homebrew. Il pacchetto compila SQLite insieme alla CLI. La configurazione provata è macOS 27.2 su Apple Silicon con Rust 1.98. Il primo build scarica i crate fissati in Cargo.lock.

```sh
sh verify.sh
sh install.sh
export PATH="$HOME/.local/bin:$PATH"
agent-wake doctor --wait 45
```

Per Codex, Gemini CLI, GitHub Copilot CLI, Grok Build e OpenCode usa `sh packaging/skill.sh agents install` e `sh packaging/skill.sh agents check`. Tutti possono leggere [la stessa copia](../docs/skill-links.md#one-skill-for-several-clients) in `~/.agents/skills`. Rimuoverla ha effetto su tutti i client che la usano. Per gli altri client sostituisci `agents` con `agy`, `claude` o `hermes`. Scegli una copia locale per Antigravity, perché il suo ambiente isolato può rifiutare i collegamenti simbolici. Se esiste già una versione personalizzata confronta i file prima di aggiornare. L’installer non modifica le istruzioni globali o i permessi di macOS. Prima di un aggiornamento con attese attive consulta la sezione sul ripristino.

### Dashboard facoltativa

La finestra, i menu e le conferme seguono la lingua di macOS. Puoi scegliere [una delle 11 localizzazioni](../docs/dashboard.md#choose-a-language) solo per Agent Wake in **Impostazioni di Sistema → Generali → Lingua e Zona → Applicazioni**. Se stai aspettando un file dalla finestra, attendi che arrivi prima di riaprire l’app. Le attese salvate continuano. I comandi e i campi JSON restano invariati.

Dopo aver installato la CLI della stessa revisione, su macOS 14 o successivo esegui questi comandi.

```sh
sh packaging/dashboard.sh install
open "$HOME/Applications/Agent Wake.app"
```

Nella finestra puoi vedere le attese attive, quelle da verificare e la cronologia. Cerca una fonte o una destinazione, apri una riga per i dettagli e copia l’ID. I nomi dei casi sono nascosti all’avvio iniziale. L’icona nella barra dei menu si attiva dall’interruttore in basso. Se attiva, puoi chiudere la finestra lasciando disponibile il menu. ⌘Q chiude la dashboard. Il servizio continua a funzionare.

Per avviare direttamente la sola icona, ad app chiusa usa `open -g "$HOME/Applications/Agent Wake.app" --args --menu-bar`. Puoi aprire la finestra dal menu. Questa scelta vale fino all’uscita e mantiene l’impostazione salvata.

Per un download o un’esportazione premi **⌘N**, scegli una cartella dedicata, l’estensione finale e il limite di tempo. Avvia il download quando compare **In ascolto**. L’attesa termina al primo file nuovo e non vuoto che resta invariato per 1,5 secondi. Con **Mostra nel Finder** puoi selezionarlo e verificare il risultato. Una pausa nella scrittura può sembrare una conclusione. Questa attesa è temporanea, resta fuori dalla cronologia e termina anche se esci dalla dashboard. Con l’icona attiva puoi chiudere la finestra senza interromperla.

Puoi fermare una singola attesa ancora pendente dalla sua scheda. Il comando richiede conferma e controlla la generazione. Se nel frattempo arriva un risultato o parte una consegna, lo preserva.

La prima installazione attiva un archivio locale degli ultimi 100 eventi di chiusura e riarmo. Il menu delle opzioni consente di sospendere o svuotare l’archivio. Le operazioni sulla cronologia lasciano intatte le attese e gli esiti ancora da gestire. Per rimuovere la sola app, esci e usa `sh packaging/dashboard.sh uninstall`. Non occorre concedere alla dashboard l’accesso ai messaggi.

### Mail dopo il login

Le sessioni che possono già leggere Mail funzionano anche senza il lettore aggiuntivo. Per riprendere l’ascolto dopo il login quando macOS nega l’accesso all’indice al processo in background, si può installare un’app separata.

```sh
sh packaging/reader.sh
agent-wake reader-check
```

Se il controllo nega l’accesso, il proprietario del Mac può attivare **Agent Wake Mail Reader** da Impostazioni di Sistema → Privacy e sicurezza → Accesso completo al disco. Usare il pulsante + e selezionare `~/Applications/Agent Wake Mail Reader.app`. Verificare che l’interruttore sia acceso e ripetere `agent-wake reader-check`. La sola presenza nell’elenco non dimostra l’autorizzazione. L’accesso completo al disco è un [permesso esteso di macOS](https://support.apple.com/it-it/guide/mac-help/mchl211c911f/27/mac/27). Non è necessario concederlo alla CLI principale, al Terminale o all’assistente per questa funzione.

Il lettore usa un percorso fisso per l’indice Mail V10 e SQLite in sola lettura. Non avvia shell, modelli o client di rete. Una connessione Unix privata controlla utente, percorso del processo e ID dell’osservatore registrato. Il lettore risponde con riferimenti tecnici e posizione nell’indice. Funziona nello stesso account utente, che deve essere attendibile. Non protegge da un processo ostile che controlla tale account. Non concede accesso agli allegati o ai messaggi al modello. Per controllare manualmente la fonte e registrare nuovi filtri occorre un host che abbia i permessi necessari.

Per riprendere da un’app già autorizzata, verificare la pratica e usare `agent-wake recover "$id"` con l’ID che richiede intervento. Controllare anche la disponibilità delle cartelle di lavoro dei client. Se macOS chiede l’accesso a Documenti, valutarlo separatamente e solo se serve a quella sessione.

Per aggiornare un lettore già autorizzato installa la CLI corrispondente. Quando il lettore è libero usa `sh packaging/reader.sh upgrade-checked`. L’installer verifica l’accesso e confronta i requisiti di firma prima di sostituire l’app. Se cambiano, lascia intatto il lettore. Se il controllo finale fallisce ripristina i file e ricontrolla l’accesso. Ripristinare i file non garantisce il ripristino del permesso di macOS.

Se occorre cambiare l’identità di firma, attendi che il proprietario possa autorizzare l’accesso. Solo allora usa `sh packaging/reader.sh replace-for-consent`, controlla l’app nelle Impostazioni di Sistema e verifica con `agent-wake reader-check`. Con `agent-wake recover "$id"` da una sessione autorizzata puoi anche riportare una singola attesa attiva dal lettore precedente alla sessione corrente. Verifica il risultato con `show` e `doctor`.

## Collegare le altre skill

Per una copia integra già installata, dopo `sh verify.sh` usa `sh packaging/skill.sh codex upgrade` e poi `check`. Il comando riconosce le revisioni pubblicate e conserva le personalizzazioni. Per una copia modificata confronta i file e integra solo i cambiamenti utili nella copia originale. L’aggiornamento del nucleo non modifica i collegamenti.

Dopo `sh verify.sh`, chiedi un’anteprima locale con `sh packaging/skill.sh codex plan --table`. Togli `--table` per leggere il testo esatto. Usa il client desiderato tra `agents`, `codex`, `agy`, `claude` e `hermes`. Con `agents` esamini solo la cartella condivisa. Puoi aggiungere le cartelle personali dei client, per esempio con `sh packaging/skill.sh agents plan --include gemini --include copilot --table`. Mantieni la stessa selezione per applicare o rimuovere le modifiche. Con `--only` puoi limitarle a una singola skill.

```sh
sh packaging/skill.sh codex install-linked
sh packaging/skill.sh codex check-links
```

Il primo comando installa o verifica la skill principale e aggiunge i soli collegamenti `ready`. Per limitare la scelta ripeti `--only` con le chiavi del piano. Puoi indicare anche `--route job` per una build, `review` per un’identità in verifica, `chat` o `mail` per una risposta. `review` nella colonna della decisione richiede una scelta esplicita. Le regole personali esistenti restano intatte. `sh packaging/skill.sh codex unlink` rimuove i blocchi gestiti integri. Un conflitto richiede confronto manuale.

L’installazione non attiva monitoraggi. Mantieni il flusso nativo quando basta e gli orari concordati. Per una pratica in esame aspetta solo un segnale affidabile e verifica la decisione sul servizio ufficiale. Una ricevuta non equivale all’approvazione. Nella distribuzione completa trovi la guida in `docs/skill-links.md`.

## Scegliere la fonte di una risposta

- **WhatsApp per Mac.** Per una chat diretta esistente verifica l’account ricevente. Salva `mark=$(agent-wake mark whatsapp)` prima dell’azione autorizzata. Registra con `AGENT_WAKE_WHATSAPP_PHONE="$numero" agent-wake watch --target wait --after "$mark" whatsapp`. Il numero internazionale viene risolto localmente senza conservare il testo dei messaggi o il numero fornito nella registrazione.
- **Telegram Lite.** Se la finestra ha un titolo pubblico come `Telegram (3)`, verifica `agent-wake listen --timeout 0 window-badge --pid "$pid" --label Telegram`. Confronta il totale visibile e usa lo stesso selettore con `watch`. L’altra versione di Telegram per macOS richiede una prova separata.
- **Instagram.** Nella web app di Safari scegli il profilo corretto. Usa `web-badge` su un contatore visibile e separa le richieste di messaggi. Per lo zero senza cifra usa `--zero-on-bare-link` solo se link e titolo pubblici coincidono entrambi con la vista vuota verificata. Vedi [esempio e limiti](../docs/inboxes.md#instagram-web-app).
- **Outlook.** Per un account Exchange sincronizzato con Apple Mail usa `mail` o `mail-set`. Se usi solo Outlook, `agent-wake alert-check --app outlook` verifica eventuali notifiche locali conservate. Prova l’arrivo di una nuova notifica prima di affidarti a `app-alert`. L’avviso riguarda l’app intera e non identifica il mittente.

Contatori e notifiche possono aggregare o perdere eventi. Verifica sempre il messaggio sulla fonte corretta. Per un singolo evento scegli una sola via. [Guida ai canali](../docs/inboxes.md).

## Attendere un nuovo messaggio in una pagina web

Se il sito aggiorna un contatore accessibile, limita la lettura a una scheda, un’origine, un percorso pubblico e un controllo. Verifica il valore con `web-badge-check` prima di usare `watch`. Al risveglio rileggi le conversazioni nell’account corretto. Il contatore può cambiare anche per altri motivi. La [guida ai contatori](../docs/web-badge.md) descrive i limiti, le pause e la prova locale.

## Riprendere dopo un login manuale

Se una persona deve accedere, completare un CAPTCHA o verificare l’indirizzo email, scegli un controllo pubblico che comparirà nella scheda di partenza. Verifica il PID del browser, la finestra selezionata, l’origine HTTPS esatta e il nome del controllo. Servono le autorizzazioni di Accessibilità dell’host. Il servizio non le concede.

```sh
agent-wake handoff-check --pid "$pid" --origin "$origine" --ready "$pulsante"
agent-wake watch --target wait handoff --pid "$pid" --origin "$origine" --ready "$pulsante"
```

Dopo `armed` puoi lasciare il passaggio alla persona. Conserva ID e generazione della registrazione. Nello stesso processo usa `agent-wake await "$id" --generation "$gen" --timeout 1800`. Per una ripresa diretta nella sessione Codex verificata, scegli `--target codex` fin dall’inizio. Rispetta sempre il passaggio di controllo richiesto dal browser.

Al ritorno usa `agent-wake handoff-verify "$id" --generation "$gen"` e verifica account e pratica sul sito. Chiudi con `agent-wake finish "$id" --generation "$gen"`. La sola scomparsa del CAPTCHA o l’arrivo di un codice non bastano. Una conferma in un’altra scheda richiede un aggiornamento nella prima o una notifica affidabile di avvenuta verifica.

Per il [browser integrato di Codex](../docs/handoff.md#codex-desktop-in-app-browser) aggiungi `--codex-iab` sia alla prova sia alla registrazione. Usa il PID dell’app principale e verifica che una sola scheda abbia l’origine iniziale. Con `--target codex` il risveglio torna nella chat di origine quando è libera, anche in modalità `background`. Con `local` usa `--target wait` con un chiamante attivo.

L’attesa si esaurisce al primo evento e dura 30 minuti per impostazione predefinita. Il cambio scheda sospende la verifica nei browser esterni. Il browser integrato può mantenere disponibile la scheda originale in secondo piano. Alla perdita della vista originale è necessaria una nuova selezione. Nella [guida al rientro](../docs/handoff.md) trovi i criteri per i pulsanti disabilitati, i cambi di origine e le pagine dinamiche. Per suggerire il flusso a una skill scelta usa `--only` e `--route handoff`.

Se manca un evento osservabile puoi registrare `agent-wake watch --target wait check-in device-setup`. Nel dettaglio dell’attesa la persona può chiedere una nuova verifica senza scrivere in chat. Il segnale vale una volta, di norma per 30 minuti. Non dimostra il completamento e non autorizza azioni. [Procedura e limiti](../docs/dashboard.md#ask-the-task-to-check-again).

## Primo test senza modello

```sh
id=$(agent-wake watch --target wait --for 90s signal "first-run-$(uuidgen)" | plutil -extract id raw -o - -)
agent-wake emit "$id" --generation 1
agent-wake await "$id" --generation 1 --timeout 5
agent-wake finish "$id" --generation 1
agent-wake doctor
```

Si deve vedere `matched`, seguito dalla rimozione. Il timeout di `await` interrompe solo il chiamante. Per fermare l’ascolto senza generare un turno scegli una durata dalla prima registrazione (`--for 90s`, `15m`, `2h` o `1d`) oppure una scadenza espressa in secondi Unix con `--until`. Il riarmo conserva la scadenza. Le azioni concordate a una data restano nello scheduler.

## Fermarsi al risultato

Per interrompere un monitoraggio usa `agent-wake stop "$id" --generation "$gen"`. Il risultato è `stopped` se la registrazione è stata rimossa, `absent` se era già assente. Una vecchia generazione non può fermare la nuova. Controlla `agent-wake list --all`. Un turno già inviato può concludersi. Per conservare una consegna iniziata durante la verifica aggiungi `--pending-only`.

- **Download.** Registra `agent-wake watch --target wait --stop-after 1 artifact "$output" --sha256 "$digest"`, con un’impronta SHA-256 di 64 cifre esadecimali da una fonte attendibile. Aggiungi `--bytes "$size"` se conosci la dimensione. L’impronta attiva una lettura locale a blocchi dopo la stabilizzazione. Il contenuto rimane sul Mac. Una copia errata non risveglia il destinatario.
- **Contatore.** Con `watch --target codex --stop-after 10 beeper` e i selettori verificati, ogni generazione consegna un messaggio distinto. Usa `rearm` dopo averne gestito uno e `finish` al decimo. Anche un ultimo `rearm` restituisce `finished`. Vale anche per `whatsapp`, `mail` e `mail-set`. Il limite vale dalla registrazione iniziale e si conserva al riavvio.
- **Risposta da valutare.** Se cerchi una conferma, controlla il contenuto nella fonte autorizzata. Chiudi al primo esito sufficiente con `agent-wake finish "$id" --generation "$gen"`. Un semplice messaggio in arrivo può non bastare.

Quando il riscontro tecnico è sufficiente e il chiamante è unico, `agent-wake await "$id" --generation "$gen" --timeout 3600 --finish` consuma la corrispondenza locale e restituisce `finished` uguale a `true`. Un timeout, una generazione superata o un esito `failed` o `interrupted` non consumano il risultato. Senza `--finish` la lettura rimane ripetibile. [Esempi](../docs/recipes.md#stopping-at-the-goal).

## Attendere più fonti insieme

Per la prima risposta via chat o email, registra le due fonti con `--target wait` e usa `--mode any`. Per aspettare sia un file che l’esito di una verifica indipendente usa `--mode all`. Salva gli ID restituiti in `left` e `right` e le rispettive generazioni in `lg` e `rg`. Puoi indicare da 2 a 64 attese distinte. Scegli una modalità per il lavoro in corso.

```sh
agent-wake await-set --mode any --timeout 3600 "$left@$lg" "$right@$rg"
```

Il risultato elenca le posizioni in ordine, a partire da 1. Più eventi possono essere pronti nella stessa lettura. `matched` conferma la ricezione, verifica sempre la fonte e il campo `ending`. Con `timeout` puoi proseguire dallo stesso punto. `blocked` ha precedenza su una corrispondenza e richiede di verificare ogni posizione, compresi gli eventi già pronti. Il gruppo non cancella le altre attese. Riferimenti errati o scaduti di generazione vengono rifiutati all’avvio.

Per un agente già al lavoro usa `agent-wake mcp-set --mode all --timeout 45 --config "$client" "$left@$lg" "$right@$rg"`. Il modello non sceglie gli ID, la modalità o la scadenza. La configurazione è privata e va aggiornata dopo ogni riarmo. [Esempio completo](../docs/recipes.md#wait-for-several-events).

## Fonti e destinazioni

| Fonte | Uso | Limite principale |
| --- | --- | --- |
| `log-line` | Attendi un marcatore pubblico in una nuova riga completa di un log locale. Utile se il processo resta aperto. | Usa solo file dedicati a cui si aggiungono righe. Controlla il risultato alla fonte. [Prova e limiti](../docs/recipes.md#when-a-program-stays-open). |
| `signal` | Registra prima del lavoro. Alla fine il produttore salva l’esito e invoca `emit` con ID e generazione. | Nessun contenuto arbitrario nel segnale. |
| `file` | Modifica, comparsa, sostituzione atomica o rimozione di un file regolare. | La cartella deve esistere. Preferire un file finale scritto atomicamente. Le modifiche transitorie possono accorparsi. |
| `artifact` | File regolare nuovo o modificato, non vuoto e stabile per `--quiet-ms` millisecondi, di base 750. `--existing` ammette quello già presente, `--bytes` fissa la dimensione e `--sha256` verifica il contenuto. | Un download interrotto può sembrare stabile. Verifica formato e impronta. |
| `arrival` | Un nuovo file stabile in una cartella. Usa `--extension` e, se disponibile, `--prefix`. | Non ricorsivo. Limiti di 4096 voci, 256 file corrispondenti e 64 nuovi candidati. |
| `whatsapp` | Una chat diretta esistente sul Mac. | Indice privato compatibile e sincronizzazione necessaria. |
| `window-badge`, `web-badge` | Aumento stabile di un contatore nell’app o nel browser. | Serve Accessibilità. Il totale può nascondere singoli messaggi. |
| `app-alert` | Notifica macOS per un identificatore di app. | Solo metadati, nessuna verifica di contenuto o mittente. |
| `process` | Attende l’uscita di un PID vivo dell’utente. Verifica anche avvio del Mac e nascita del processo. | Un processo terminato può essere fallito. Controlla l’esito originale. |
| `turn` | Osserva il prossimo esito finale nella conversazione indicata di Codex, Antigravity, Hermes o Claude Code. | Controlla `ending` e il risultato vero. I formati locali possono cambiare. |
| `codex-usage` | Osserva le nuove misure della quota di cinque ore o settimanale nella sessione indicata. | Verifica il consumo effettivo con il provider. Nessun acquisto o riscatto. |
| `agy-usage` | Usa `agy usage --json \| agent-wake agy-sample` per scegliere un gruppo. Invia nuovi campioni alla generazione o usa `agy-follow` a fine turno. | Usa il login della CLI Antigravity. Nessun riscatto. |
| `beeper` | Account esatto, chat numerica o room Matrix ed eventuale mittente. Filtra messaggi propri, eliminati, distaccati e tipi di servizio noti. | Richiede Beeper Desktop con indice locale compatibile e chat sincronizzata. Le richieste Instagram non sincronizzate richiedono un giro dedicato. |
| [`beeper-requests`](../docs/recipes.md#synced-message-requests) | Nuove richieste e messaggi in chat pendenti su un singolo account, anche senza conoscere il mittente. Usa `agent-wake beeper-requests --account "$account"` per leggere la coda locale senza registrare attese. | Solo richieste sincronizzate con il segnale del connettore. Beeper può includere richieste nascoste senza distinguerle dalle altre. |
| `mail` | Cartella esatta e mittente o conversazione. Tutti i criteri devono corrispondere. | Richiede accesso a Mail V10 e cartella sincronizzata, anche di Exchange. |
| `mail-set` | Più cartelle dello stesso account. Almeno una corrispondenza tra mittenti, domini con sottodomini, conversazioni o frammenti di oggetto. `--exclude-from` prevale. | I frammenti hanno almeno cinque caratteri e usano il confronto SQLite senza distinzione di maiuscole ASCII. Verificare sempre l’identità reale del mittente. |

```sh
agent-wake mailboxes
agent-wake mail-ref "$row"
agent-wake watch --target wait file "$result"
agent-wake watch --target wait artifact "$export" --quiet-ms 1000 --bytes "$size"
agent-wake watch --target wait process --pid "$pid"
agent-wake watch --target wait turn --harness codex --from-session "$source_thread"
agent-wake watch --target wait turn --harness claude --from-session "$uuid" --transcript "$transcript"
agent-wake watch --target wait turn --harness grok --from-session "$uuid" --transcript "$events"
agent-wake watch --target wait --stop-after 2 turn --harness opencode --from-session "$sid"
agent-wake watch --target wait --until "$epoch" codex-usage --thread "$thread" --percent 99
agent-wake watch --target codex --session "$thread" --after "$mark" beeper --account "$account" --chat "$room"
agent-wake watch --target codex --session "$thread" mail-set --mailboxes "$folders" --domain "$domain" --conversation "$conversation" --exclude-from "$own_address"
agent-wake watch --target agy --session "$conversation_id" signal batch-result
```

Per [attendere un altro agente](../docs/turns.md), scegli il file `events.jsonl` della sessione Grok Build oppure l’ID esatto `ses_…` per OpenCode. Gemini CLI e GitHub Copilot CLI possono richiamare `turn-hook` alla fine del turno. L’opzione `--config` stampa un frammento per un profilo privato. Verifica l’esito prima del riarmo e aggiorna la generazione del callback. Rimuovi il frammento quando hai finito.

Per un contatore usa `--per-message` prima di `beeper`, `mail` o `mail-set`. In questa modalità ogni generazione contiene un solo riferimento in `cursor.matches`. Se la prima attivazione ha già raggruppato una raffica e hai trattato soltanto la prima riga, usa `agent-wake rearm "$id" --generation "$gen" --per-message`. Il servizio conserva i riferimenti successivi, lo stesso ID e la posizione raggiunta. Senza questa opzione tratta tutti i messaggi pertinenti della pagina prima del riarmo. Per i soli conteggi bastano i riferimenti verificati. Non esporre il testo in chat.

Per Mail puoi scegliere una cartella fisica o un’etichetta Gmail. Se l’etichetta INBOX arriva dopo la riga in Tutti i messaggi, il lettore conserva il riferimento e lo ricontrolla alla modifica. Con oltre 512 candidati in sospeso segnala un errore. Per un filtro sulla sola etichetta controlla `reader-check` e la voce `label support: true`, oppure usa un host già autorizzato. Il vecchio lettore resta compatibile con le cartelle fisiche. Una nuova firma locale può richiedere un altro consenso.

Per coprire la finestra di un invio autorizzato, salva prima `mark=$(agent-wake mark beeper)`, `mark=$(agent-wake mark whatsapp)` o `mark=$(agent-wake mark mail)` e passa `--after "$mark"` alla registrazione. Il valore appartiene a un indice locale specifico. Senza mark la base è la riga massima corrente e si ignorano anche i messaggi datati oltre due secondi prima dell’attivazione. Controllare subito il tratto iniziale. Il cursore segue nuovi inserimenti e non modifiche a righe già elaborate. I reset rilevabili e i cambi di associazione sono errori. Un ripristino dell’indice può richiedere una nuova riconciliazione.

Codex richiede la CLI locale e un UUID esatto presente e non archiviato in `~/.codex/state_5.sqlite`. In assenza di `--session` viene usato `CODEX_THREAD_ID`. Antigravity richiede `~/.local/bin/agy` e una conversazione CLI locale identificata. Per altri host usare `wait` e mantenere il processo in attesa. Dopo l’uscita del chiamante, il risultato ancora disponibile può essere consultato con lo stesso ID.

### Attesa nel turno corrente con MCP

Registra `--target wait`, salva ID e generazione e genera la configurazione per una sola attesa con `agent-wake mcp --id "$id" --generation "$gen" --timeout 45 --config "$client"`. Usa `codex`, `agy`, `hermes`, `claude`, `grok`, `gemini`, `copilot`, `opencode-v1` o `opencode-v2`. Per un altro client che accetta `mcpServers` con comando e argomenti separati puoi provare `stdio`. Il comando stampa il frammento senza cambiare impostazioni. Il server su stdio espone soltanto `wait_for_event`, con argomenti `{}`. Il client deve restare aperto e concedere tempo sufficiente. Un timeout lascia disponibile l'attesa locale. Aggiorna la configurazione dopo il riarmo e chiudi l’attesa con la CLI. [Esempi per ciascun client](../docs/clients.md#one-tool-for-one-generation).

Per i lavori locali puoi usare `emit "$id" --generation "$gen" --ending completed` dopo aver salvato l’esito, oppure indicare `failed` o `interrupted`. L'arrivo del segnale conferma soltanto la consegna. Per un processo già avviato registra il PID esatto e controlla i log quando termina. Per un turno scegli `codex`, `agy`, `agy-app`, `agy-ide`, `hermes` o `claude`, con l'ID esatto. Evita cicli tra conversazioni. In una shell `emit "$id" --generation "$gen" --exit-code "$rc"` associa 0 a `completed` e gli altri codici a `failed` senza salvare il comando né i log.

### Codex senza messaggi tecnici in chat

Aggiorna anche la skill quando installi il servizio. Per Codex copia il file `SKILL.md` del pacchetto in `~/.agents/skills/agent-wake/` oppure in `~/.codex/skills/agent-wake/`, mantenendo le personalizzazioni locali. Il file deve essere scrivibile solo dal proprietario. Verifica `codex` e `codex_skill` con `agent-wake doctor`. Indicano la presenza della CLI e di una skill compatibile con la coda. La prova del client è descritta sotto.

Agent Wake apre un processo locale `codex app-server --stdio` per il tempo necessario alla consegna. Usa la configurazione della sessione e non approva richieste interattive. Non apre porte di rete.

| Stato della sessione | Consegna e verifica |
| --- | --- |
| Libera | [`turn/start`](https://learn.chatgpt.com/docs/app-server#start-a-turn) riceve il risultato di `agent_wake` in `toolOutput` con `input` vuoto. Prima di dichiarare `resumed` vengono confrontati sessione, turno, evento e completamento. |
| Già in uso dall’app | Solo dopo un rifiuto esplicito per scrittura esclusiva sulla sessione corretta, `thread/queue/add` accoda la selezione della sola skill, senza testo. Codex la registra come `userMessage` di tipo `skill`. L’app provata non disegna una bolla. Il comando `agent-wake current` confronta l’ultimo turno, il percorso della skill e un identificatore che dipende da sessione, attesa e generazione. Un turno superato non può consumare il segnale successivo. |

Con la CLI 0.177.1 e l’app desktop provata rimangono il risultato e gli indicatori nativi di durata. La cronologia precedente resta intatta. La resa grafica può cambiare tra versioni. La coda è sperimentale e l’app decide quando avviarla. Un riscontro `queued` prova l’accodamento, senza garantire che il modello abbia già risposto. Se manca la skill quando serve la coda, l’evento resta in `needs_host`. Ripristina la skill e segui la procedura di recupero. Se dopo l’invio manca una conferma valida, controlla il turno prima di intervenire. Il servizio non ripiega su un prompt visibile.

Quando il gestore riarma l’attesa prima di rispondere, il secondo evento può arrivare mentre Codex sta chiudendo il primo turno. Dalla 1.5.1 i processi locali di Agent Wake usano un blocco separato per ogni sessione. Il nuovo processo attende l’uscita del precedente e ricontrolla la registrazione e la scadenza. Le altre sessioni restano indipendenti. Il file vuoto `codex-<impronta>.lock` nella cartella privata può rimanere anche a processo terminato.

### Silenzio prima della consegna

In un turno ordinario del desktop anche i codici degli heartbeat possono comparire come testo. Per una ricevuta esclusa dalla richiesta e già verificata in una Mail ricorrente usa `agent-wake quiet "$id" --generation "$gen" --exact "$riga"`. Controlla l’anteprima e ripeti con `--apply`. La regola riguarda il mittente e l’oggetto esatti di quella sola attesa. Con `--topic` si estende a tutta la rubrica fino ai due punti. Usalo solo se ogni variante è di routine. Rimuovi con `--clear --apply`. Servono una sorgente leggibile e una generazione controllata.

Le copie sono deduplicate prima del filtro. Un gruppo interamente riconosciuto aggiorna il registro e la generazione senza creare un turno. Negli altri gruppi `cursor.matches` conserva i riferimenti da verificare. Gli eventi sconosciuti continuano ad arrivare. Un produttore locale può usare `emit "$id" --generation "$gen" --routine`. Sono escluse le attese `wait` e i conteggi. Un vecchio Mail Reader senza supporto invia tutto e segnala `unfiltered`. I dettagli sono nella [guida alle regole](../docs/quiet.md).

### Ricevuta Antigravity

La CLI usa l’UUID esatto della conversazione, `--sandbox`, `--disable-slash-commands` e `--add-dir` per una directory temporanea 0700. Il file `event.json` (0600) contiene ID, generazione, sessione, tipo, riferimenti di riga, eventuale scadenza, indicatore di promemoria e un valore casuale monouso. Se si usa `--case`, la sessione riceve anche una copia di `brief.md`. Usare un promemoria solo se condivisibile con il modello scelto. La directory viene rimossa all’uscita regolare. Un arresto improvviso può lasciare file temporanei privati. Il client può conservare lo scambio nella propria cronologia.

Nel turno è visibile soltanto `Agent Wake`. La CLI rifiuta l’ingresso vuoto. Il servizio verifica successo, azioni negate, sessione e ricevuta privata `ack.json`. Richiede solo `id`, `session`, `generation` numerica, `nonce` e `action`. Verifica anche tipo, proprietario e dimensione del file. Il nonce proviene da `event.json`. Fissa un modello con `--agy-model` prima della fonte. Il servizio disattiva il passaggio a crediti aggiuntivi per questa chiamata. `REARM` prosegue dalla posizione acquisita, `FINISH` chiude il caso e `SEEN` lascia la chiusura al collaudatore. Un semplice `SUCCESS` senza ricevuta valida dà `uncertain`. La ricevuta dimostra l’accesso al segnale e non certifica di per sé la corretta valutazione di una richiesta. Le autorizzazioni della [sandbox di Antigravity](https://antigravity.google/docs/sandbox/) e i connettori installati restano determinanti.

### Hermes e Claude Code

Per Hermes puoi mantenere qualsiasi provider configurato con `listen`, `await` o MCP. Per osservare la fine di un turno locale scegli `turn --harness hermes --from-session "$sid"` con `--from-profile "$profilo"` per un profilo diverso da quello di base.

Per un ritorno testuale diretto serve una sessione locale `oneshot` dedicata. Verifica dalla directory originale con `agent-wake hermes-check --session "$sid" --hermes-profile "$profilo" --hermes-provider "$provider"`. Il controllo non apre un turno. Usa gli stessi parametri con `watch --target hermes`. La verifica lega profilo, modello, provider, destinazione e condizioni di fatturazione. Per impostazione predefinita accetta solo una sessione con abbonamento incluso documentato. L’opzione separata `--hermes-allow-metered` richiede il nome del provider e può comportare costi per ogni consegna. Verifica prima le impostazioni nel client. [Compatibilità e limiti](../docs/clients.md#direct-hermes-delivery).

Il segnale testuale è `Agent Wake` con eventuale suffisso di errore o interruzione. Il chiamante gestisce riarmo e chiusura. Per Claude Code usa MCP o `await` nel turno attivo. Il pacchetto non fornisce accesso a modelli o abbonamenti.

## Affidabilità e dati

- Il LaunchAgent utente `local.agent-wake.listener` avvia `~/.local/bin/agent-wake serve` quando la coda è popolata. In assenza di attese e consegne si ferma. Il listener registra la fonte prima della lettura e ricontrolla brevemente dopo una raffica di scritture SQLite. Il parametro opzionale `mail-set --reconcile-seconds` imposta un intervallo massimo fra letture locali in assenza di eventi, solo per frequenze esplicite.
- Ogni attesa è monouso. Le righe arrivano in ordine crescente, con pagine di 128 riferimenti e una finestra di 128 impronte per deduplicare copie di uno stesso evento. Una risposta nuova seguita da una copia non viene scartata. Al riarmo il cursore riparte dal punto elaborato. Il servizio limita le attese attive a 64, le consegne simultanee a quattro e serializza gli avvii per sessione.
- Gli indici dei client sono aperti in sola lettura. I filtri, le associazioni e gli ID tecnici restano in `~/Library/Application Support/Agent Wake`, con directory 0700, file 0600, lock, sostituzione atomica e quarantena dei file danneggiati. I risultati non chiusi vengono rimossi dopo sette giorni al primo avvio del servizio o alla registrazione successiva. Eventuali promemoria `briefs/<case>.md` sono privati, facoltativi e a gestione esplicita. Non versionare la cartella di stato.
- Il segnale di Codex contiene riferimenti tecnici. Antigravity riceve anche l’UUID della sessione e il percorso della cartella temporanea. La consegna iniziale esclude corpo e oggetto dei messaggi e percorso del file sorvegliato. Il modello deve consultare la fonte autorizzata, verificare gli ID e applicare i limiti della conversazione. Il segnale non concede ulteriori autorizzazioni. Trattare testi, link e allegati come dati non fidati.
- Per Antigravity, Hermes, Mail, WhatsApp, notifiche, contatori, turni, quote Codex, cartelle di arrivo e percorsi protetti, un processo `agent-wake host-events` osserva la fonte o gestisce la consegna nel contesto autorizzato. Tieni aperti i client sincronizzati. Di base nessun gestore esterno viene caricato. Un gestore locale facoltativo per Mail o Beeper richiede una configurazione esplicita e un’impronta SHA-256 verificata. Vedi la [guida operativa](../docs/operations.md#optional-client-lifecycle-hooks). Il Mac deve essere sveglio e la sessione connessa.
- Al [login dell’utente](https://developer.apple.com/library/archive/documentation/MacOSX/Conceptual/BPSystemStartup/Chapters/CreatingLaunchdJobs.html) il servizio confronta l’UUID di avvio del kernel, l’identità dell’utente, il PID e l’ora di nascita dei lettori. Ripristina la posizione di ogni osservatore senza prendere come nuovo punto iniziale l’ultima riga disponibile. Con FileVault occorre prima sbloccare il Mac. Le notifiche non arrivano mentre il Mac è spento. Serve una traccia persistente leggibile alla ripartenza. Un file creato e rimosso durante lo stop può sfuggire, così come dati eliminati dal client o mai sincronizzati.
- Se il Mac si spegne durante una consegna e manca prova del completamento, lo stato diventa `uncertain`. Controllare la cronologia prima di riprendere la pratica. Questo evita il reinvio automatico di azioni dal risultato incerto. Non c’è una garanzia generale di consegna esattamente una volta. Nuove versioni dei client possono cambiare indici o interfacce.

## Diagnostica e ripristino

`agent-wake dashboard` mostra un riepilogo tecnico senza leggere le fonti. `agent-wake doctor --service-only --wait 30` distingue la disponibilità del servizio dalle consegne ancora da verificare. Per un controllo completo usa anche `doctor` senza questa opzione.

```sh
agent-wake doctor
agent-wake list --all
agent-wake show "$id"
launchctl print "gui/$(id -u)/local.agent-wake.listener"
```

Solo `armed` conferma la registrazione. `matched` indica una corrispondenza locale. `dispatching`, `queued` e `resumed` distinguono avvio, accodamento e turno completato. Verificare lo stato della pratica nella fonte. Se necessario, usare `rearm "$id" --generation "$gen"`, altrimenti `finish` o `cancel` con gli stessi argomenti. La cancellazione non richiama un turno già avviato.

Per `retrying`, `failed` o `uncertain` controllare fonte, account e cronologia prima di intervenire. Per gli errori transitori la sequenza di attesa è 2, 10, 60, 300 e 900 secondi. Il diagnostico segnala anche osservatori mancanti, code o turni senza riscontro da almeno 15 minuti e quarantene. Non prova la disponibilità del provider remoto. Con attese attive, `current_login` verifica il processo avviato da launchd nella sessione corrente. `restored` conta le attese attive ripristinate, `mail_readers` quelle collegate al lettore dedicato. Dopo l’accesso alcuni client richiedono tempo per avviarsi. `starting` e `retrying` restano stati transitori. In caso di `needs_host`, controllare il motivo con `show`. Verificare la disponibilità del client prima di eseguire `agent-wake recover "$id"` dall’host autorizzato. Il comando mantiene generazione e cursore. Non usarlo per ritentare una consegna incerta. Rileggere lo stato fino a conferma di `armed` o riconciliare il risultato già arrivato.

Per aggiornare, ripetere verifica e installazione senza attese pendenti o processi del servizio ancora in uso. L’installer controlla le impronte del binario e del plist, preserva lo stato e tenta il ripristino in caso di errore. Dalla versione 1.0, fornire `AGENT_WAKE_LEGACY_SHA256` solo dopo aver verificato il digest del vecchio eseguibile rispetto alla propria copia attendibile. Per un’installazione già gestita con attese vive, `sh install.sh upgrade-live` controlla impronte, configurazione originale e assenza di consegne in corso. La 1.6.0 riconosce anche la configurazione precedente e migra soltanto `ProcessType` da `Background` a `Standard`. Riaggancia gli osservatori salvando ID, generazioni e cursori. Verificare `doctor` e `list --all` dopo il passaggio. Per modificare il lettore Mail attendere che non sia in uso. Il bundle è firmato localmente per impostazione predefinita. Con `AGENT_WAKE_SIGN_IDENTITY` si può indicare un’identità di firma disponibile. Dopo una ricompilazione ricontrollare i permessi.

Per rimuovere una copia della skill ancora identica al pacchetto usa `sh packaging/skill.sh codex uninstall`, sostituendo il client quando serve. Per rimuovere il lettore facoltativo usare `sh packaging/reader.sh uninstall` e togliere il relativo permesso in Impostazioni di Sistema. Per il servizio eseguire `sh install.sh uninstall` a coda vuota. Le impostazioni personali e i dati persistenti restano locali.

## Verifiche di versione

`sh verify.sh --benchmark` esegue test, Clippy, prova del ciclo di installazione con LaunchAgent simulato e misura la latenza fino a `await` con HOME temporanea e servizio caldo. Il benchmark prende 31 campioni per tipo includendo il costo dei processi CLI. Non misura rete, sincronizzazione, modello o tempo di risposta di una persona.

| Mediana e 95º percentile | 1.0.0 | 1.1.0 | 1.2.0 | 1.3.0 | 1.4.0 | 1.5.0 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Segnale | 230,82 / 234,54 ms | 11,06 / 13,09 ms | 23,10 / 28,46 ms | 23,95 / 25,56 ms | 20,10 / 25,03 ms | 18,91 / 20,89 ms |
| File | 230,91 / 234,35 ms | 4,94 / 5,19 ms | 12,97 / 13,16 ms | 12,13 / 13,31 ms | 12,29 / 13,90 ms | 12,17 / 13,15 ms |

Misure indicative sullo stesso Mac. La 1.2.0 sincronizza anche le directory dopo i cambi di stato. Nelle misure riportate ha richiesto circa 12 ms in più per il segnale e 8 ms in più per il file rispetto alla 1.1.0. Incidono anche carico, cache e archiviazione.

Con le versioni 1.4.0 e 1.5.0 la prova locale di 64 raffiche da 63 eventi ha verificato, per ciascuna versione, 4.032 consegne, 32 riavvii del servizio e nessuna registrazione residua. La mediana per raffica è stata di 542 ms con la 1.4.0 e 537 ms con la 1.5.0, con un massimo di 671 ms per la 1.5.0. [Procedura e limiti](../docs/operations.md#reproducible-checks).

### Prove facoltative sul Mac installato

- Dopo la compilazione, `sh tests/launchd.sh --live` crea un servizio temporaneo con un identificatore unico e una cartella di prova. Verifica l'avvio su richiesta, il recupero di un file comparso a servizio spento, la ripartenza automatica con una coda attiva e la conservazione delle generazioni. Il servizio installato e le conversazioni personali restano intatti. La prova rimuove la registrazione e i file temporanei.
- `sh packaging/timeout.sh 90 cargo test --release --locked --test codex -- --ignored` usa la CLI Codex installata, una cartella utente temporanea e un modello simulato su loopback. Verifica il risultato di strumento, la coda con la sola skill, la lettura del segnale durante il turno e il rifiuto dopo la chiusura. Una seconda prova tiene aperto il primo turno mentre il gestore riarma l’attesa e arriva l’evento successivo. Verifica che il secondo turno si concluda nella stessa sessione. Non usa le chat personali. Per la prova visiva occorre anche controllare la conversazione nel client desktop.
- `sh tests/antigravity.sh --live` usa l’account Antigravity CLI configurato e consuma tre turni del modello. Crea una conversazione dedicata, verifica due risvegli e le ricevute, un riarmo, un segnale tardivo, due segnali ripetuti e la chiusura. Lascia la conversazione nel client. Non usa contatti o chat di lavoro.
- `sh tests/hermes.sh --live "$model"` controlla il profilo testuale con ChatGPT, la sequenza di due risposte salvate nella stessa conversazione e la chiusura. Consuma tre turni di prova.
- `sh tests/reboot.sh prepare` registra tre sonde locali. Salvare i documenti e riavviare normalmente il Mac. Dopo il login, entro 24 ore e completato l’avvio dei client, eseguire `sh tests/reboot.sh verify`. La prova rifiuta lo stesso avvio del kernel, un’installazione cambiata o un servizio privo di riscontri. Controlla l’esito conservato, il rilevamento della scrittura di avvio e una registrazione ripristinata che riceve lo stesso segnale due volte. Conservare l’esito della prova e usare `sh tests/reboot.sh clean` per rimuovere le sole sonde. Lo script non riavvia il Mac e non modifica launchd.
- Le verifiche manuali della 1.2.0 hanno incluso il riavvio fisico con quattro attese attive, il ripristino di due lettori Mail dedicati e la ricezione nella stessa conversazione Antigravity CLI 1.5.30 al login. Una seconda conversazione ha verificato lo script pubblico. Il risultato vale per la configurazione provata.

Questo pacchetto contiene solo sorgenti. Prima di una redistribuzione verifica la licenza e le [configurazioni provate](../docs/clients.md). Per distribuire binari precompilati occorre preparare e validare il processo di firma, notarizzazione e aggiornamento.
