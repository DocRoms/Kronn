//! KT-932 — a model that goes silent fails the run, and a run that stops frees
//! the model.
//!
//! Both halves are tested against [`SimulatedOllama`], a stand-in on a raw
//! socket. wiremock answers a request and forgets it; this one keeps watching
//! the connection, so a test can see what a real Ollama sees: whether the client
//! is still there. It also behaves like Ollama where it matters here — one
//! generation at a time on a loaded model, so a request queues behind the one
//! before it until that one finishes or its client hangs up.

use super::*;
use serial_test::serial;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicUsize, Ordering};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Notify, Semaphore};

/// What the simulated model does with the next `/api/chat` request.
#[derive(Clone, Copy)]
enum Generation {
    /// Takes the request and never says anything: weights that never finish
    /// loading, or a connection that died while the machine slept.
    Mute,
    /// `chunks` tokens, then silence for ever, the connection left open.
    Dies { chunks: usize },
    /// Slow but alive: a first token after `first_after`, then one every
    /// `every`, `chunks` in all, then a normal end.
    Alive {
        first_after: Duration,
        every: Duration,
        chunks: usize,
    },
    /// Generates for ever. Only the client hanging up ends it.
    Endless,
    /// One token and a normal end.
    Quick,
    /// Answers at once with a call to `tool`, handing control to Kronn's own
    /// executor instead of generating further.
    ToolCall { tool: &'static str },
    /// KT-1108 — sends no headers until the test opens the gate, then answers.
    HeldThenQuick,
    /// KT-1108 — one reasoning-only chunk, then nothing until the gate opens.
    ThinksUntilReleased,
    /// KT-1108 — a transient provider failure (503).
    Unavailable,
    /// KT-1108 — headers held until the gate opens, then the body held until
    /// it opens again.
    HeldHeadersThenHeldBody,
}

struct SimulatedOllama {
    base: String,
    port: u16,
    /// Generations that ended because their client was gone, not because they
    /// were finished.
    abandoned: Arc<AtomicUsize>,
    /// Pulsed once a generation has written its first token.
    started: Arc<Notify>,
    /// KT-1108 — what a held generation waits for; the test opens it.
    gate: Arc<Notify>,
}

impl SimulatedOllama {
    async fn start(script: Vec<Generation>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let port = listener.local_addr().unwrap().port();
        let abandoned = Arc::new(AtomicUsize::new(0));
        let started = Arc::new(Notify::new());
        let script = Arc::new(Mutex::new(VecDeque::from(script)));
        // The model server's one runner slot.
        let slot = Arc::new(Semaphore::new(1));
        let (abandoned_for_server, started_for_server) = (abandoned.clone(), started.clone());
        let gate = Arc::new(Notify::new());
        let gate_for_server = gate.clone();
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                tokio::spawn(serve(
                    stream,
                    slot.clone(),
                    script.clone(),
                    abandoned_for_server.clone(),
                    started_for_server.clone(),
                    gate_for_server.clone(),
                ));
            }
        });
        Self {
            base: format!("http://127.0.0.1:{port}"),
            port,
            abandoned,
            started,
            gate,
        }
    }

    /// Wait until `count` generations have been abandoned by their client. A
    /// loaded host stalls a test for more than 10 s (KT-2389): [`SETTLE`] holds.
    async fn wait_abandoned(&self, count: usize) {
        let waited = tokio::time::timeout(SETTLE, async {
            while self.abandoned.load(Ordering::SeqCst) < count {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await;
        assert!(
            waited.is_ok(),
            "the model server never saw its client hang up ({} abandoned, wanted {count}): \
             the generation is still running for nobody",
            self.abandoned.load(Ordering::SeqCst)
        );
    }

    /// The request that comes next. Behind a generation nobody reads it would
    /// wait for ever; with the model free it is answered at once.
    async fn assert_next_request_is_served(&self) {
        let client = reqwest::Client::new();
        let response = tokio::time::timeout(
            SETTLE,
            client
                .post(format!("{}/api/chat", self.base))
                .json(&serde_json::json!({"model": "sim-model", "stream": true}))
                .send(),
        )
        .await
        .expect("the next request queued behind a generation nobody reads")
        .expect("the model server answered");
        let body = tokio::time::timeout(SETTLE, response.text())
            .await
            .expect("the answer arrived")
            .expect("readable");
        assert!(body.contains(r#""done":true"#), "{body}");
    }
}

async fn serve(
    stream: TcpStream,
    slot: Arc<Semaphore>,
    script: Arc<Mutex<VecDeque<Generation>>>,
    abandoned: Arc<AtomicUsize>,
    started: Arc<Notify>,
    gate: Arc<Notify>,
) {
    let (mut read, mut write) = stream.into_split();
    let Some(path) = read_request(&mut read).await else {
        return;
    };
    if path != "/api/chat" {
        // The runner's model probes (`/api/show`, `/api/version`, …): not
        // served, and it carries on with its portable defaults.
        let _ = write
            .write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
            .await;
        return;
    }
    let generation = script
        .lock()
        .unwrap()
        .pop_front()
        .unwrap_or(Generation::Quick);
    // One generation at a time. A client that gives up while it waits its turn
    // leaves the queue.
    let permit = tokio::select! {
        permit = slot.acquire_owned() => permit.expect("slot"),
        _ = hung_up(&mut read) => return,
    };
    let finished = tokio::select! {
        outcome = generate(&mut write, generation, &started, &gate) => outcome.is_ok(),
        _ = hung_up(&mut read) => false,
    };
    if !finished {
        abandoned.fetch_add(1, Ordering::SeqCst);
    }
    drop(permit);
}

/// Request head and body, and the path asked for.
async fn read_request(read: &mut OwnedReadHalf) -> Option<String> {
    read_request_body(read).await.map(|(path, _)| path)
}

async fn read_request_body(read: &mut OwnedReadHalf) -> Option<(String, Vec<u8>)> {
    let mut buffer = Vec::new();
    let mut chunk = [0u8; 2048];
    let head_end = loop {
        if let Some(at) = buffer.windows(4).position(|window| window == b"\r\n\r\n") {
            break at + 4;
        }
        let read_now = read.read(&mut chunk).await.ok()?;
        if read_now == 0 {
            return None;
        }
        buffer.extend_from_slice(&chunk[..read_now]);
    };
    let head = String::from_utf8_lossy(&buffer[..head_end]).into_owned();
    let path = head.lines().next()?.split_whitespace().nth(1)?.to_owned();
    let length = head
        .lines()
        .find_map(|line| {
            line.to_ascii_lowercase()
                .strip_prefix("content-length:")
                .and_then(|value| value.trim().parse::<usize>().ok())
        })
        .unwrap_or(0);
    while buffer.len() < head_end + length {
        let read_now = read.read(&mut chunk).await.ok()?;
        if read_now == 0 {
            return None;
        }
        buffer.extend_from_slice(&chunk[..read_now]);
    }
    Some((path, buffer[head_end..head_end + length].to_vec()))
}

/// Resolves when the client closes its end.
async fn hung_up(read: &mut OwnedReadHalf) {
    let mut sink = [0u8; 256];
    loop {
        match read.read(&mut sink).await {
            Ok(0) | Err(_) => return,
            Ok(_) => {}
        }
    }
}

async fn write_chunk(write: &mut OwnedWriteHalf, data: &str) -> std::io::Result<()> {
    write
        .write_all(format!("{:x}\r\n{data}\r\n", data.len()).as_bytes())
        .await?;
    write.flush().await
}

async fn write_token(write: &mut OwnedWriteHalf, text: &str) -> std::io::Result<()> {
    let line = format!(
        r#"{{"message":{{"role":"assistant","content":"{text}"}},"done":false}}{}"#,
        "\n"
    );
    write_chunk(write, &line).await
}

async fn generate(
    write: &mut OwnedWriteHalf,
    generation: Generation,
    started: &Notify,
    gate: &Notify,
) -> std::io::Result<()> {
    const HEAD: &[u8] =
        b"HTTP/1.1 200 OK\r\nContent-Type: application/x-ndjson\r\nTransfer-Encoding: chunked\r\n\r\n";
    match generation {
        Generation::Mute => std::future::pending().await,
        Generation::Dies { chunks } => {
            write.write_all(HEAD).await?;
            for index in 0..chunks {
                write_token(write, &format!("tok{index}")).await?;
                started.notify_one();
                tokio::time::sleep(Duration::from_millis(30)).await;
            }
            std::future::pending().await
        }
        Generation::Alive {
            first_after,
            every,
            chunks,
        } => {
            tokio::time::sleep(first_after).await;
            write.write_all(HEAD).await?;
            for index in 0..chunks {
                write_token(write, &format!("tok{index}")).await?;
                started.notify_one();
                tokio::time::sleep(every).await;
            }
            finish(write).await
        }
        Generation::Endless => {
            write.write_all(HEAD).await?;
            loop {
                write_token(write, "tok").await?;
                started.notify_one();
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        }
        Generation::Quick => {
            write.write_all(HEAD).await?;
            write_token(write, "ok").await?;
            finish(write).await
        }
        Generation::HeldThenQuick => {
            gate.notified().await;
            write.write_all(HEAD).await?;
            write_token(write, "ok").await?;
            finish(write).await
        }
        Generation::ThinksUntilReleased => {
            write.write_all(HEAD).await?;
            write_chunk(
                write,
                concat!(
                    r#"{"message":{"role":"assistant","content":"","thinking":"secret-plan"},"done":false}"#,
                    "\n"
                ),
            )
            .await?;
            started.notify_one();
            gate.notified().await;
            write_token(write, "ok").await?;
            finish(write).await
        }
        Generation::HeldHeadersThenHeldBody => {
            gate.notified().await;
            write.write_all(HEAD).await?;
            write.flush().await?;
            gate.notified().await;
            write_token(write, "ok").await?;
            finish(write).await
        }
        Generation::Unavailable => {
            write
                .write_all(b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 4\r\nConnection: close\r\n\r\nbusy")
                .await?;
            write.flush().await
        }
        Generation::ToolCall { tool } => {
            write.write_all(HEAD).await?;
            write_chunk(
                write,
                &format!(
                    r#"{{"message":{{"content":"","tool_calls":[{{"function":{{"name":"{tool}","arguments":{{}}}}}}]}},"done":false}}{}"#,
                    "\n"
                ),
            )
            .await?;
            started.notify_one();
            finish(write).await
        }
    }
}

async fn finish(write: &mut OwnedWriteHalf) -> std::io::Result<()> {
    write_chunk(
        write,
        concat!(
            r#"{"message":{"role":"assistant","content":""},"done":true,"#,
            r#""prompt_eval_count":5,"eval_count":2}"#,
            "\n"
        ),
    )
    .await?;
    write.write_all(b"0\r\n\r\n").await?;
    write.flush().await
}

/// What a test needs to start the native Ollama path against the simulation.
async fn start_native(
    base: &str,
    idle: Option<Duration>,
    cancel: Option<&tokio_util::sync::CancellationToken>,
    format: Option<&serde_json::Value>,
) -> Result<AgentProcess, String> {
    start_ollama_http_with_idle(
        &AgentType::Ollama,
        None,
        "think about it",
        "",
        "sim-model",
        format,
        Some(base),
        None,
        None,
        None,
        None,
        false,
        cancel,
        None,
        None,
        None,
        idle,
        None,
        None,
        None,
    )
    .await
}

async fn drain(process: &mut AgentProcess) -> String {
    let mut text = String::new();
    while let Some(line) = process.next_line().await {
        text.push_str(&line);
    }
    text
}

fn stderr_of(process: &AgentProcess) -> String {
    process.stderr_capture.lock().unwrap().join("\n")
}

// ─── native HTTP: stop and cancel free the model (DoD 3) ─────────────────────

#[derive(Clone, Copy, Debug)]
enum Stop {
    /// The consumer kills the run: a stall, a size cap, a terminal signal.
    Kill,
    /// The caller's token fires: the Stop button, the batch budget.
    Cancel,
    /// The consumer walks away without a word: a timeout teardown.
    Drop,
}

#[tokio::test]
#[serial]
async fn stopping_a_native_ollama_run_frees_the_model_for_the_next_request() {
    for stop in [Stop::Kill, Stop::Cancel, Stop::Drop] {
        let ollama = SimulatedOllama::start(vec![Generation::Endless, Generation::Quick]).await;
        let cancel = tokio_util::sync::CancellationToken::new();
        let mut running = start_native(&ollama.base, None, Some(&cancel), None)
            .await
            .expect("the run starts");
        tokio::time::timeout(SETTLE, ollama.started.notified())
            .await
            .expect("the model is generating");
        assert!(running.next_line().await.is_some(), "{stop:?}: tokens flow");

        match stop {
            Stop::Kill => running.kill().await,
            Stop::Cancel => cancel.cancel(),
            Stop::Drop => drop(running),
        }

        ollama.wait_abandoned(1).await;
        ollama.assert_next_request_is_served().await;
    }
}

// ─── native HTTP: a dead stream fails with its reason (DoD 1) ────────────────

#[tokio::test]
#[serial]
async fn a_native_ollama_stream_that_goes_mute_fails_the_run_and_frees_the_model() {
    let ollama =
        SimulatedOllama::start(vec![Generation::Dies { chunks: 2 }, Generation::Quick]).await;
    let started = std::time::Instant::now();
    let mut running = start_native(&ollama.base, Some(LIVING_IDLE), None, None)
        .await
        .expect("the run starts");

    let text = tokio::time::timeout(ROOMY, drain(&mut running))
        .await
        .expect("the silence ends the run");
    let silence = started.elapsed();

    assert_eq!(text, "tok0tok1", "what arrived before the silence is kept");
    assert!(
        silence >= LIVING_IDLE && silence < LIVING_IDLE + SETTLE,
        "the run ended on the silence, not before and not never: {silence:?}"
    );
    let status = running.child.wait().await.expect("lifeline");
    assert!(!status.success(), "a dead stream is a failed run");
    let reason = stderr_of(&running);
    assert!(
        reason
            .lines()
            .any(crate::agents::idle_watchdog::is_stall_reason),
        "the failure says why: {reason}"
    );
    let said = format!("Ollama sent no data for {} s", LIVING_IDLE.as_secs());
    assert!(reason.contains(&said), "{reason}");
    assert!(
        crate::agents::idle_watchdog::is_stall_error(&reason),
        "a step's on_timeout routing still recognises it: {reason}"
    );

    ollama.wait_abandoned(1).await;
    ollama.assert_next_request_is_served().await;
}

#[tokio::test]
#[serial]
async fn a_native_ollama_model_that_never_starts_fails_the_start_and_frees_the_model() {
    let ollama = SimulatedOllama::start(vec![Generation::Mute, Generation::Quick]).await;
    let started = std::time::Instant::now();
    let start = start_native(&ollama.base, Some(Duration::from_secs(1)), None, None);
    let error = match tokio::time::timeout(ROOMY, start)
        .await
        .expect("the silence ends the start")
    {
        Ok(_) => panic!("a model that says nothing cannot have started a run"),
        Err(error) => error,
    };

    assert!(
        started.elapsed() >= Duration::from_secs(1) && started.elapsed() < SETTLE,
        "{:?}",
        started.elapsed()
    );
    assert!(
        crate::agents::idle_watchdog::is_stall_error(&error),
        "recognised as a stall: {error}"
    );
    assert!(
        error.contains("without ever sending a first token"),
        "{error}"
    );
    assert!(
        !error.contains("unreachable"),
        "the server was reached and said nothing: {error}"
    );

    ollama.wait_abandoned(1).await;
    ollama.assert_next_request_is_served().await;
}

// ─── native HTTP: a slow but living model is not cut (DoD 2) ─────────────────

#[tokio::test]
#[serial]
async fn a_slow_but_living_native_ollama_run_is_not_cut() {
    // A first token after 0.5 s, then a token every 0.5 s: 32.5 s in all against
    // the delay. A budget on the whole run would have cut it; a silence limit
    // never sees one.
    let ollama = SimulatedOllama::start(vec![Generation::Alive {
        first_after: Duration::from_millis(500),
        every: Duration::from_millis(500),
        chunks: 64,
    }])
    .await;
    let mut running = start_native(&ollama.base, Some(LIVING_IDLE), None, None)
        .await
        .expect("the run starts");

    let text = drain(&mut running).await;

    assert_eq!(
        text,
        (0..64).map(|i| format!("tok{i}")).collect::<String>(),
        "{}",
        stderr_of(&running)
    );
    assert!(
        running.child.wait().await.expect("lifeline").success(),
        "{}",
        stderr_of(&running)
    );
    assert!(!stderr_of(&running).contains("stalled"));
    assert_eq!(ollama.abandoned.load(Ordering::SeqCst), 0);
}

#[tokio::test]
#[serial]
async fn a_request_that_is_not_streamed_is_allowed_its_whole_generation() {
    // A constrained-JSON request answers once, when it is finished: there is
    // nothing on the wire while it runs, and that says nothing about whether
    // the model is alive.
    let ollama = SimulatedOllama::start(vec![Generation::Alive {
        first_after: Duration::from_millis(1500),
        every: Duration::from_millis(10),
        chunks: 1,
    }])
    .await;
    let schema = serde_json::json!({"type": "object"});
    let mut running = start_native(
        &ollama.base,
        Some(Duration::from_secs(1)),
        None,
        Some(&schema),
    )
    .await
    .expect("a silent non-streamed request is not a dead one");

    assert_eq!(drain(&mut running).await, "tok0");
    assert!(running.child.wait().await.expect("lifeline").success());
}

// ─── native HTTP: Kronn's own tool execution is not model silence ────────────
//
// Review follow-up on KT-932, point 2 — confirming on the native HTTP path too
// that a LOCAL tool Kronn runs between two model requests (a build, a slow
// read) is not mistaken for the model going silent: nothing reads from the
// stream while the tool executes, so there is no watchdog running to trip.

/// A tool that simply takes a while, standing in for a build or a test run.
struct SlowTool {
    busy: Duration,
}

#[async_trait::async_trait]
impl crate::agents::tools::ToolExecutor for SlowTool {
    fn catalogue(&self) -> Vec<serde_json::Value> {
        vec![serde_json::json!({
            "type": "function",
            "function": {
                "name": "slow_tool",
                "description": "Takes a while, like a build or a test run.",
                "parameters": {"type": "object", "properties": {}},
            },
        })]
    }

    async fn execute(
        &self,
        call: &crate::agents::tools::ToolCall,
    ) -> crate::agents::tools::ToolOutcome {
        tokio::time::sleep(self.busy).await;
        crate::agents::tools::ToolOutcome {
            call: call.clone(),
            content: serde_json::json!({"ok": true}),
            ok: true,
        }
    }
}

#[tokio::test]
#[serial]
async fn a_local_tool_running_longer_than_the_idle_delay_is_not_mistaken_for_a_silent_model() {
    let idle = Duration::from_millis(300);
    let ollama = SimulatedOllama::start(vec![
        Generation::ToolCall { tool: "slow_tool" },
        Generation::Quick,
    ])
    .await;
    let executor: std::sync::Arc<dyn crate::agents::tools::ToolExecutor> =
        std::sync::Arc::new(SlowTool { busy: idle * 3 });
    let mut running = start_ollama_http_with_idle(
        &AgentType::Ollama,
        None,
        "run the slow tool",
        "",
        "sim-model",
        None,
        Some(&ollama.base),
        None,
        Some(executor),
        None,
        None,
        false,
        None,
        None,
        None,
        None,
        Some(idle),
        None,
        None,
        None,
    )
    .await
    .expect("the run starts");

    let text = drain(&mut running).await;

    assert_eq!(
        text, "ok",
        "the tool's result fed back, and the model answered"
    );
    assert!(
        running.child.wait().await.expect("lifeline").success(),
        "{}",
        stderr_of(&running)
    );
    assert!(
        !stderr_of(&running).contains("stalled"),
        "{}",
        stderr_of(&running)
    );
}

// ─── ACP: the agent that holds the connection (the 30/09 incident) ───────────

/// An `opencode acp` stand-in, started with `python3`. On a prompt it does one
/// of three things, chosen by `FIXTURE_MODE`:
/// - `hold_ollama` — what OpenCode does with a local model: waits on a request
///   to the model server, saying nothing over ACP. The request is sent at
///   start-up, so a stalled interpreter cannot outlast the delay before it
///   reaches the server (KT-2389);
/// - `hold_fd` — the same without a network: it and a helper it starts both hold
///   fd 3, a pipe the test keeps the other end of, and say nothing over ACP;
/// - `slow_alive` — a model that thinks for a long time, reporting each thought,
///   and only then answers.
#[cfg(unix)]
const ACP_AGENT: &str = r#"
import json, os, socket, subprocess, sys, time

def send(frame):
    sys.stdout.write(json.dumps(frame) + "\n")
    sys.stdout.flush()

def update(kind, text):
    send({"jsonrpc": "2.0", "method": "session/update", "params": {
        "sessionId": "idle-session",
        "update": {"sessionUpdate": kind, "content": {"type": "text", "text": text}}}})

mode = os.environ["FIXTURE_MODE"]
# An interpreter slow to come up, as on a loaded host.
time.sleep(float(os.environ.get("FIXTURE_SLOW_START", "0")))
if mode.startswith("mute_"):
    # Holds the line from the start, like a runtime whose MCP servers are up.
    subprocess.Popen(["sleep", "3600"], close_fds=False)
    os.write(3, b"up")
if mode == "hold_ollama":
    conn = socket.create_connection(("127.0.0.1", int(os.environ["OLLAMA_PORT"])))
    body = b'{"model":"sim-model","stream":true}'
    conn.sendall(b"POST /api/chat HTTP/1.1\r\nHost: sim\r\nContent-Length: %d\r\n\r\n%s"
                 % (len(body), body))
for line in sys.stdin:
    message = json.loads(line)
    method = message.get("method")
    if method == "initialize" and mode == "mute_initialize":
        continue
    if method == "session/new" and mode == "mute_session":
        continue
    if method == "session/new" and mode == "mute_error_session":
        send({"jsonrpc": "2.0", "id": message["id"],
              "error": {"code": -32603, "message": "MCP config rejected by the runtime"}})
        continue
    if method == "initialize":
        send({"jsonrpc": "2.0", "id": message["id"], "result": {
            "protocolVersion": 1,
            "agentCapabilities": {"sessionCapabilities": {}, "promptCapabilities": {},
                                  "sessionCancellation": {}}}})
    elif method == "session/new":
        send({"jsonrpc": "2.0", "id": message["id"], "result": {"sessionId": "idle-session"}})
    elif method == "session/prompt":
        if mode == "hold_ollama":
            while conn.recv(4096):
                pass
            time.sleep(3600)
        elif mode == "hold_fd":
            subprocess.Popen(["sleep", "3600"], close_fds=False)
            os.write(3, b"up")
            time.sleep(3600)
        elif mode == "tool_updates":
            # Two overlapping tools, progress only, never a word of text
            # until the answer, 32 s later: busy, not silent.
            for index in range(80):
                time.sleep(0.4)
                for call in ("build", "tests"):
                    send({"jsonrpc": "2.0", "method": "session/update", "params": {
                        "sessionId": "idle-session",
                        "update": {"sessionUpdate": "tool_call_update", "toolCallId": call,
                                   "title": call, "status": "in_progress"}}})
            for call in ("build", "tests"):
                send({"jsonrpc": "2.0", "method": "session/update", "params": {
                    "sessionId": "idle-session",
                    "update": {"sessionUpdate": "tool_call_update", "toolCallId": call,
                               "status": "completed"}}})
            update("agent_message_chunk", "built and tested")
            send({"jsonrpc": "2.0", "id": message["id"], "result": {"stopReason": "end_turn"}})
        elif mode == "slow_alive":
            for index in range(64):
                time.sleep(0.5)
                update("agent_thought_chunk", "thinking %d" % index)
            update("agent_message_chunk", "the answer")
            send({"jsonrpc": "2.0", "id": message["id"], "result": {"stopReason": "end_turn"}})
"#;

/// A pipe standing in for a connection to the model server: the agent's process
/// group inherits the write end as fd 3, the test keeps the read end. The read
/// end sees end-of-file only once EVERY holder of the write end is gone — what a
/// model server sees when its client hangs up.
#[cfg(unix)]
struct AgentLine {
    read: std::os::fd::RawFd,
    write: std::sync::atomic::AtomicI32,
}

#[cfg(unix)]
#[derive(Debug, PartialEq, Eq)]
enum LineState {
    /// Something was written.
    Data,
    /// Open, nothing to read.
    Quiet,
    /// Every holder is gone.
    Closed,
}

#[cfg(unix)]
impl AgentLine {
    fn open() -> Self {
        let mut fds = [0i32; 2];
        // SAFETY: plain pipe/fcntl calls on descriptors this function just made.
        unsafe {
            assert_eq!(libc::pipe(fds.as_mut_ptr()), 0, "pipe");
            // Neither end follows a spawn by accident; the agent gets its copy
            // from the explicit `dup2` in `start_acp_agent`.
            libc::fcntl(fds[0], libc::F_SETFD, libc::FD_CLOEXEC);
            libc::fcntl(fds[1], libc::F_SETFD, libc::FD_CLOEXEC);
            let flags = libc::fcntl(fds[0], libc::F_GETFL);
            libc::fcntl(fds[0], libc::F_SETFL, flags | libc::O_NONBLOCK);
        }
        Self {
            read: fds[0],
            write: std::sync::atomic::AtomicI32::new(fds[1]),
        }
    }

    /// The test's own copy of the write end must go once the agent has its own,
    /// or the line could never close.
    fn release_write(&self) {
        let fd = self.write.swap(-1, Ordering::SeqCst);
        if fd >= 0 {
            // SAFETY: the descriptor is owned by `self` and closed exactly once.
            unsafe { libc::close(fd) };
        }
    }

    fn state(&self) -> LineState {
        let mut seen = LineState::Quiet;
        let mut buffer = [0u8; 64];
        loop {
            // SAFETY: reads into a local buffer from a descriptor `self` owns.
            let count = unsafe { libc::read(self.read, buffer.as_mut_ptr().cast(), buffer.len()) };
            match count {
                0 => return LineState::Closed,
                n if n > 0 => seen = LineState::Data,
                _ => return seen,
            }
        }
    }

    async fn wait_for(&self, wanted: LineState, within: Duration) -> bool {
        tokio::time::timeout(within, async {
            loop {
                // Data is consumed as it is seen; only the line closing is final.
                let state = self.state();
                if state == wanted || state == LineState::Closed {
                    return state == wanted;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap_or(false)
    }
}

#[cfg(unix)]
impl Drop for AgentLine {
    fn drop(&mut self) {
        self.release_write();
        // SAFETY: owned by `self`, closed exactly once.
        unsafe { libc::close(self.read) };
    }
}

#[cfg(unix)]
#[derive(Default)]
struct AcpRun<'a> {
    mode: &'a str,
    ollama_port: Option<u16>,
    line: Option<&'a AgentLine>,
    idle: Option<Duration>,
    cancel: Option<&'a tokio_util::sync::CancellationToken>,
    timeouts: Option<crate::acp::AcpRequestTimeouts>,
    slow_start: Option<Duration>,
    /// Told before the first startup request, a `mute_` stand-in being up.
    up: Option<&'a StandInUp>,
}

/// When a `mute_` stand-in came up: a bound measured from there counts
/// Kronn's own start, not the interpreter's.
#[cfg(unix)]
#[derive(Default)]
struct StandInUp {
    at: std::sync::OnceLock<std::time::Instant>,
    notify: Notify,
}

#[cfg(unix)]
impl StandInUp {
    fn elapsed(&self) -> Duration {
        self.at.get().expect("the stand-in came up").elapsed()
    }
}

#[cfg(unix)]
async fn start_acp_agent(run: AcpRun<'_>, project: &tempfile::TempDir) -> AgentProcess {
    try_start_acp_agent(run, project)
        .await
        .expect("the ACP run starts")
}

#[cfg(unix)]
async fn try_start_acp_agent(
    run: AcpRun<'_>,
    project: &tempfile::TempDir,
) -> Result<AgentProcess, String> {
    let mut command = tokio::process::Command::new("python3");
    command
        .args(["-c", ACP_AGENT])
        .env("FIXTURE_MODE", run.mode);
    if let Some(delay) = run.slow_start {
        command.env("FIXTURE_SLOW_START", delay.as_secs_f64().to_string());
    }
    if let Some(port) = run.ollama_port {
        command.env("OLLAMA_PORT", port.to_string());
    }
    if let Some(line) = run.line {
        let write = line.write.load(Ordering::SeqCst);
        // SAFETY: runs between fork and exec, and only calls async-signal-safe
        // functions (`dup2`, `fcntl`).
        unsafe {
            command.pre_exec(move || {
                if write == 3 {
                    // Already where it should be, but still close-on-exec.
                    libc::fcntl(3, libc::F_SETFD, 0);
                } else if libc::dup2(write, 3) < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
    }
    let mut transport =
        crate::acp::AcpJsonRpcTransport::spawn(crate::acp::AcpAgent::OpenCode, command, false)
            .await
            .expect("the stand-in agent starts");
    if let Some(timeouts) = run.timeouts {
        transport = transport.with_request_timeouts(timeouts);
    }
    let transport: Arc<dyn crate::acp::AcpTransport> = Arc::new(transport);
    if let Some(line) = run.line {
        line.release_write();
        // Python's own start-up (seconds on a loaded host) is over before the
        // first startup bound runs (KT-2360).
        if run.mode.starts_with("mute_") {
            assert!(
                line.wait_for(LineState::Data, ROOMY).await,
                "the stand-in agent comes up"
            );
        }
    }
    if let Some(up) = run.up {
        let _ = up.at.set(std::time::Instant::now());
        up.notify.notify_one();
    }
    let tokens = crate::models::setup::TokensConfig {
        anthropic: None,
        openai: None,
        google: None,
        keys: Vec::new(),
        disabled_overrides: Vec::new(),
    };
    let _saved = crate::core::config::test_saved_access::set(&AgentType::OpenCode, true);
    start_agent_with_config(AgentStartConfig {
        idle_timeout: run.idle,
        cancel_token: run.cancel.cloned(),
        test_acp_transport: Some(transport),
        full_access: true,
        // KT-2451 — OpenCode is launched at Accès complet only.
        access: crate::core::access_launch::native_step_access(&AgentType::OpenCode, true).as_ref(),
        ..AgentStartConfig::new(
            &AgentType::OpenCode,
            project.path().to_str().unwrap(),
            "think about it",
            &tokens,
            crate::agents::runner::RegisteredProjects::Known(Vec::new()),
        )
    })
    .await
}

/// A bound no answer of the stand-in comes near, even on a loaded host: the
/// timeout that ends a test whose own bound failed to.
const ROOMY: Duration = Duration::from_secs(120);

/// The longest a test waits, from the stand-in being up, for what must end it:
/// Kronn's own part took 16 s at load 83, and [`ROOMY`] fires 60 s later still.
const SETTLE: Duration = Duration::from_secs(60);

/// The silence delay of a run that must stay alive: sixty times a stand-in's
/// longest pause (0.5 s). Scheduler stalls beat 1 s at load 20 to 83, and 10 s
/// at load 40 to 55 (KT-2389). Each living run lasts longer than this delay.
const LIVING_IDLE: Duration = Duration::from_secs(30);

/// Startup budgets no answer reaches: a test that checks a phase's bound
/// shortens that one alone.
#[cfg(unix)]
fn startup_timeouts() -> crate::acp::AcpRequestTimeouts {
    crate::acp::AcpRequestTimeouts {
        control: ROOMY,
        session_setup: ROOMY,
        prompt: ROOMY,
    }
}

/// A runtime that never answers one startup phase: the start fails within
/// that phase's bound, names it, and its whole process group is gone.
#[cfg(unix)]
async fn a_mute_startup_phase_fails_fast(mode: &str, phase: &str, bound: Duration) -> String {
    let line = AgentLine::open();
    let project = tempfile::tempdir().unwrap();
    std::fs::write(
        project.path().join(".mcp.json"),
        r#"{"mcpServers": {"Hang": {"command": "sh", "args": ["-c", "cat"]},
            "Ghost": {"command": "kronn-test-no-such-mcp-command"}}}"#,
    )
    .unwrap();
    let timeouts = match phase {
        "initialize" => crate::acp::AcpRequestTimeouts {
            control: bound,
            ..startup_timeouts()
        },
        _ => crate::acp::AcpRequestTimeouts {
            session_setup: bound,
            ..startup_timeouts()
        },
    };
    let up = StandInUp::default();
    let error = match try_start_acp_agent(
        AcpRun {
            mode,
            line: Some(&line),
            timeouts: Some(timeouts),
            up: Some(&up),
            ..Default::default()
        },
        &project,
    )
    .await
    {
        Ok(_) => panic!("{mode}: a runtime that never answers must not start"),
        Err(error) => error,
    };
    let waited = up.elapsed();
    // Under the phase's default too: a start that fell back to it kept no bound.
    let default = match phase {
        "initialize" => crate::acp::AcpRequestTimeouts::DEFAULT.control,
        _ => crate::acp::AcpRequestTimeouts::DEFAULT.session_setup,
    };
    assert!(
        waited >= bound && waited < SETTLE.min(default),
        "{mode}: failed on its own bound: {waited:?}"
    );
    let timeout = crate::agents::acp_start::AcpStartFailure::from_error(&error)
        .unwrap_or_else(|| panic!("{mode}: a structured start timeout: {error}"));
    assert_eq!(
        serde_json::to_value(timeout.phase).unwrap(),
        serde_json::json!(phase)
    );
    assert!(
        line.wait_for(LineState::Closed, SETTLE).await,
        "{mode}: the runtime and what it started are killed"
    );
    error
}

#[cfg(unix)] // runs a POSIX shell script fixture; relies on POSIX process groups and signals
#[tokio::test]
#[serial]
async fn an_acp_runtime_that_never_answers_initialize_is_stopped_with_its_phase() {
    let error =
        a_mute_startup_phase_fails_fast("mute_initialize", "initialize", Duration::from_secs(1))
            .await;
    // The header's seconds are the measured wait, rounded; the helper checks the timing.
    let timeout = crate::agents::acp_start::AcpStartFailure::from_error(&error).unwrap();
    assert!(
        error.contains(&format!(
            "OpenCode did not answer initialization within {} s",
            timeout.secs
        )),
        "{error}"
    );
}

#[cfg(unix)] // runs a POSIX shell script fixture; relies on POSIX process groups and signals
#[tokio::test]
#[serial]
async fn an_acp_runtime_that_never_opens_its_session_names_the_project_servers() {
    let error =
        a_mute_startup_phase_fails_fast("mute_session", "session", Duration::from_secs(2)).await;
    let timeout = crate::agents::acp_start::AcpStartFailure::from_error(&error).unwrap();
    assert_eq!(
        timeout.servers,
        vec!["Hang".to_string()],
        "the project server is named; one whose command is missing was never declared"
    );
    assert!(
        error.contains(&format!(
            "OpenCode did not open its session within {} s",
            timeout.secs
        )),
        "{error}"
    );
}

/// A run busy with tool updates for longer than the delay, with no text at
/// all until its answer, is not cut, and it tells consumers that its own
/// watchdog owns inactivity, so their text timers stand down.
#[cfg(unix)] // relies on POSIX process groups and signals
#[tokio::test]
#[serial]
async fn an_acp_run_busy_with_tool_updates_outlives_the_delay() {
    let project = tempfile::tempdir().unwrap();
    let started = std::time::Instant::now();
    let mut running = start_acp_agent(
        AcpRun {
            mode: "tool_updates",
            idle: Some(LIVING_IDLE),
            timeouts: Some(startup_timeouts()),
            ..Default::default()
        },
        &project,
    )
    .await;
    assert!(running.activity_watched());
    let text = drain(&mut running).await;
    // Counted from before the start, which only adds to the 32 s of updates.
    assert!(
        started.elapsed() > LIVING_IDLE,
        "busy past the delay: {:?}",
        started.elapsed()
    );
    assert_eq!(text, "built and tested", "{}", stderr_of(&running));
    assert!(running.child.wait().await.expect("lifeline").success());
}

/// A runtime that answers `session/new` with an error is settled with that
/// error and its phase at once, never left to a silent retry.
#[cfg(unix)] // relies on POSIX process groups and signals
#[tokio::test]
#[serial]
async fn an_acp_session_refused_by_the_runtime_is_a_settled_start_failure() {
    a_refused_session_is_settled_at_once(None).await;
}

/// KT-2360 — the same refusal from an interpreter that takes 1.5 s to come up,
/// as Python does on a loaded host: its start-up is no startup phase's time.
#[cfg(unix)] // relies on POSIX process groups and signals
#[tokio::test]
#[serial]
async fn a_slow_interpreter_start_leaves_a_refused_session_in_its_phase() {
    a_refused_session_is_settled_at_once(Some(Duration::from_millis(1_500))).await;
}

#[cfg(unix)]
async fn a_refused_session_is_settled_at_once(slow_start: Option<Duration>) {
    let line = AgentLine::open();
    let project = tempfile::tempdir().unwrap();
    std::fs::write(
        project.path().join(".mcp.json"),
        r#"{"mcpServers":{"Chrome DevTools":{"command":"sh","args":["-c","cat"]},
            "Ghost":{"command":"kronn-test-no-such-mcp-command"}}}"#,
    )
    .unwrap();
    let up = StandInUp::default();
    let Err(error) = try_start_acp_agent(
        AcpRun {
            mode: "mute_error_session",
            line: Some(&line),
            timeouts: Some(startup_timeouts()),
            slow_start,
            up: Some(&up),
            ..Default::default()
        },
        &project,
    )
    .await
    else {
        panic!("a refused session must not start");
    };
    assert!(
        up.elapsed() < SETTLE,
        "no wait on a bound: {:?}",
        up.elapsed()
    );
    let failure = crate::agents::acp_start::AcpStartFailure::from_error(&error)
        .unwrap_or_else(|| panic!("a structured start failure: {error}"));
    assert_eq!(
        failure.phase,
        crate::agents::acp_start::AcpStartPhase::Session
    );
    assert_eq!(failure.servers, ["Chrome DevTools"], "{failure:?}");
    assert!(
        failure
            .detail
            .as_deref()
            .is_some_and(|detail| detail.contains("MCP config rejected by the runtime")),
        "{failure:?}"
    );
    assert!(line.wait_for(LineState::Closed, SETTLE).await);
}

/// A stop during startup ends the start at once and kills the runtime.
#[cfg(unix)] // relies on POSIX process groups and signals
#[tokio::test]
#[serial]
async fn stopping_during_startup_ends_the_start_and_kills_the_runtime() {
    let line = AgentLine::open();
    let project = tempfile::tempdir().unwrap();
    let cancel = tokio_util::sync::CancellationToken::new();
    let stopper = cancel.clone();
    let up = Arc::new(StandInUp::default());
    let stand_in = up.clone();
    tokio::spawn(async move {
        stand_in.notify.notified().await;
        tokio::time::sleep(Duration::from_millis(300)).await;
        stopper.cancel();
    });
    let Err(error) = try_start_acp_agent(
        AcpRun {
            mode: "mute_session",
            line: Some(&line),
            cancel: Some(&cancel),
            timeouts: Some(startup_timeouts()),
            up: Some(&*up),
            ..Default::default()
        },
        &project,
    )
    .await
    else {
        panic!("a stopped start must not start");
    };
    assert!(
        up.elapsed() < SETTLE,
        "the stop, not the session bound, ended it: {:?}",
        up.elapsed()
    );
    assert!(error.contains("ACP start cancelled"), "{error}");
    assert!(line.wait_for(LineState::Closed, SETTLE).await);
}

/// The delay a reasoning-only turn must outlive: twelve thoughts 0.5 s apart
/// last twice as long.
const REASONING_DELAY: Duration = Duration::from_secs(3);

/// Runs one scripted ACP turn on the inactivity watchdog, as an adapted
/// runtime's prompt would.
async fn run_scripted_turn(turn: Turn, idle: Duration) -> AgentProcess {
    let project = tempfile::tempdir().unwrap();
    let transport = Arc::new(ScriptedAcp {
        turn,
        cancelled: AtomicUsize::new(0),
        shut_down: AtomicUsize::new(0),
    });
    run_acp_session(
        AcpSessionRequest {
            step_tools: None,
            agent_type: &AgentType::OpenCode,
            work_dir: project.path(),
            prompt: "think",
            system_context: "",
            project_path: "",
            model_flag: None,
            reasoning_effort: None,
            parent_cancel: None,
            discussion_id: None,
            resume_id: None,
            session_store: None,
            fallback_prompt: None,
            provenance: None,
            activity: None,
            idle_timeout: Some(idle),
            run_progress: None,
        },
        transport,
    )
    .await
    .expect("the scripted turn starts")
}

/// A turn that only reasons for twice the delay is alive, not silent. The
/// paused clock makes every gap exact, so machine load cannot decide it.
#[tokio::test(start_paused = true)]
async fn a_turn_that_only_thinks_outlives_the_delay() {
    let started = tokio::time::Instant::now();
    let mut running = run_scripted_turn(
        Turn::Thinks {
            thoughts: 12,
            gap: Duration::from_millis(500),
        },
        REASONING_DELAY,
    )
    .await;
    let text = drain(&mut running).await;
    assert_eq!(text, "the answer", "{}", stderr_of(&running));
    assert_eq!(started.elapsed(), Duration::from_secs(6), "twice the delay");
    assert!(running.child.wait().await.expect("lifeline").success());
}

/// The control: the same turn with its thoughts spaced past the delay is cut
/// on the delay exactly, so the test above can fail.
#[tokio::test(start_paused = true)]
async fn thoughts_spaced_past_the_delay_are_cut_on_the_delay() {
    let started = tokio::time::Instant::now();
    let mut running = run_scripted_turn(
        Turn::Thinks {
            thoughts: 2,
            gap: Duration::from_millis(3_500),
        },
        REASONING_DELAY,
    )
    .await;
    assert_eq!(drain(&mut running).await, "");
    assert_eq!(started.elapsed(), REASONING_DELAY);
    assert!(!running.child.wait().await.expect("lifeline").success());
    let reason = stderr_of(&running);
    assert!(reason.contains(idle_watchdog::NO_FIRST_TOKEN), "{reason}");
}

/// Every reasoning frame of an adapted CLI reaches the host as a `Thought`,
/// the event the watchdog counts as progress. No clock is involved.
#[cfg(unix)]
async fn reasoning_frames_become_thoughts(
    transport: Arc<dyn crate::acp::AcpTransport>,
    project: &tempfile::TempDir,
    answer: &str,
) {
    use crate::acp::AcpSessionEvent;
    let mut host = crate::acp::AcpHost::new(1, transport);
    host.negotiate(crate::acp::AcpInitialize {
        protocol_version: 1,
        cwd: project.path().to_string_lossy().into(),
        mcp_servers: vec![],
    })
    .await
    .expect("the adapter negotiates");
    let target = host.create_session().await.expect("a session");
    let (tx, mut rx) = mpsc::channel(64);
    host.prompt(&target, "think", tx)
        .await
        .expect("the turn ends");
    let mut events = Vec::new();
    while let Some(event) = rx.recv().await {
        events.push(event);
    }
    let answered = events
        .iter()
        .position(|event| *event == AcpSessionEvent::TextDelta(answer.into()))
        .unwrap_or_else(|| panic!("the answer arrives: {events:?}"));
    let thoughts = events[..answered]
        .iter()
        .filter(|event| **event == AcpSessionEvent::Thought)
        .count();
    assert_eq!(thoughts, 12, "one proof of life per frame: {events:?}");
}

#[cfg(unix)] // fixture is a POSIX shell script (cat, printf) standing in for the agent CLI
#[tokio::test]
#[serial]
async fn a_claude_turn_that_only_thinks_is_not_cut() {
    let project = tempfile::tempdir().unwrap();
    let fixture = crate::acp::test_support::write_fixture_script(
        project.path(),
        r#"
cat >/dev/null
for i in 1 2 3 4 5 6 7 8 9 10 11 12; do
  printf '%s\n' '{"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"thinking_delta","thinking":"hmm"}}}'
done
printf '%s\n' '{"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"thought it through"}}}'
printf '%s\n' '{"type":"result","subtype":"success","usage":{"input_tokens":1,"output_tokens":2}}'
"#,
    );
    let adapter = crate::acp::ClaudeAcpAdapter::new(
        None,
        None,
        false,
        None,
        crate::acp::AcpSessionScope::new(Some(project.path().to_path_buf()), "reasoning"),
    )
    .with_program(&fixture);
    reasoning_frames_become_thoughts(Arc::new(adapter), &project, "thought it through").await;
}

#[cfg(unix)] // fixture is a POSIX shell script (cat, printf) standing in for the agent CLI
#[tokio::test]
#[serial]
async fn a_codex_turn_that_only_reasons_is_not_cut() {
    let project = tempfile::tempdir().unwrap();
    let fixture = crate::acp::test_support::write_fixture_script(
        project.path(),
        r#"
cat >/dev/null
printf '%s\n' '{"type":"thread.started","thread_id":"th-reasoning"}'
for i in 1 2 3 4 5 6 7 8 9 10 11 12; do
  printf '%s\n' "{\"type\":\"item.updated\",\"item\":{\"id\":\"r1\",\"type\":\"reasoning\",\"text\":\"step $i\"}}"
done
printf '%s\n' '{"type":"item.completed","item":{"id":"m1","type":"agent_message","text":"reasoned it out"}}'
printf '%s\n' '{"type":"turn.completed","usage":{"input_tokens":1,"cached_input_tokens":0,"output_tokens":2}}'
"#,
    );
    let adapter = crate::acp::CodexAcpAdapter::new(
        None,
        None,
        false,
        None,
        None,
        crate::acp::AcpSessionScope::new(Some(project.path().to_path_buf()), "reasoning"),
    )
    .with_program(&fixture);
    reasoning_frames_become_thoughts(Arc::new(adapter), &project, "reasoned it out").await;
}

/// Runs a stand-in codex silent for about three delays after its thread
/// started. `grows` says whether it writes to its session file meanwhile.
#[cfg(unix)]
async fn silent_codex_turn(grows: bool) -> (String, bool, String) {
    let project = tempfile::tempdir().unwrap();
    let home = tempfile::tempdir().unwrap();
    let day = home.path().join("sessions/2026/12/22");
    std::fs::create_dir_all(&day).unwrap();
    let session = day.join("rollout-2026-12-22T10-00-00-th-silent.jsonl");
    std::fs::write(&session, "start\n").unwrap();
    let work = if grows {
        format!("printf 'x\\n' >> '{}'", session.display())
    } else {
        ":".to_owned()
    };
    let fixture = crate::acp::test_support::write_fixture_script(
        project.path(),
        &format!(
            r#"
cat >/dev/null
printf '%s\n' '{{"type":"thread.started","thread_id":"th-silent"}}'
i=0
while [ $i -lt 48 ]; do {work}; sleep 0.5; i=$((i+1)); done
printf '%s\n' '{{"type":"item.completed","item":{{"id":"m1","type":"agent_message","text":"reasoned it out"}}}}'
printf '%s\n' '{{"type":"turn.completed","usage":{{"input_tokens":1,"cached_input_tokens":0,"output_tokens":2}}}}'
"#
        ),
    );
    let adapter = crate::acp::CodexAcpAdapter::new(
        None,
        None,
        false,
        None,
        None,
        crate::acp::AcpSessionScope::new(Some(project.path().to_path_buf()), "silent"),
    )
    .with_program(&fixture)
    .with_session_files(home.path(), Duration::from_millis(200));
    let mut running = run_acp_session(
        AcpSessionRequest {
            step_tools: None,
            agent_type: &AgentType::Codex,
            work_dir: project.path(),
            prompt: "think",
            system_context: "",
            project_path: "",
            model_flag: None,
            reasoning_effort: None,
            parent_cancel: None,
            discussion_id: None,
            resume_id: None,
            session_store: None,
            fallback_prompt: None,
            provenance: None,
            activity: None,
            idle_timeout: Some(Duration::from_secs(8)),
            run_progress: None,
        },
        Arc::new(adapter),
    )
    .await
    .expect("the turn starts");
    let text = tokio::time::timeout(ROOMY, drain(&mut running))
        .await
        .expect("the turn ends");
    let success = running.child.wait().await.expect("lifeline").success();
    (text, success, stderr_of(&running))
}

/// KT-2634 — reasoning without a summary prints nothing; the session file grows.
#[cfg(unix)] // fixture is a POSIX shell script standing in for codex
#[tokio::test]
#[serial]
async fn a_codex_turn_silent_on_stdout_lives_while_its_session_file_grows() {
    let (text, success, stderr) = silent_codex_turn(true).await;
    assert_eq!(text, "reasoned it out", "{stderr}");
    assert!(success, "{stderr}");
}

#[cfg(unix)] // fixture is a POSIX shell script standing in for codex
#[tokio::test]
#[serial]
async fn a_codex_turn_with_no_sign_at_all_is_cut_and_says_so() {
    let (_, success, stderr) = silent_codex_turn(false).await;
    assert!(!success, "{stderr}");
    assert!(
        crate::agents::idle_watchdog::is_stall_error(&stderr),
        "{stderr}"
    );
    assert!(
        stderr.contains("and its session file did not grow either"),
        "{stderr}"
    );
}

/// The prompt half: a session that opens, then never says a word. The run
/// fails on the configured delay with the no-first-token reason the discussion
/// turns into its own message, and the process group is gone.
#[cfg(unix)] // relies on POSIX process groups and signals
#[tokio::test]
#[serial]
async fn an_acp_prompt_that_never_answers_fails_on_the_delay_and_is_killed() {
    let line = AgentLine::open();
    let project = tempfile::tempdir().unwrap();
    let mut running = start_acp_agent(
        AcpRun {
            mode: "mute_prompt",
            line: Some(&line),
            idle: Some(Duration::from_secs(1)),
            timeouts: Some(startup_timeouts()),
            ..Default::default()
        },
        &project,
    )
    .await;
    let started = std::time::Instant::now();
    assert!(drain(&mut running).await.is_empty());
    assert!(
        started.elapsed() < SETTLE,
        "the delay, not the prompt bound, ended it: {:?}",
        started.elapsed()
    );
    assert!(!running.child.wait().await.expect("lifeline").success());
    let reason = running.captured_stderr_flushed().await.join("\n");
    assert!(reason.contains(idle_watchdog::NO_FIRST_TOKEN), "{reason}");
    assert!(
        line.wait_for(LineState::Closed, SETTLE).await,
        "the silent runtime is killed with its process group"
    );
}

/// DoD 3 for ACP, against the simulated Ollama — the agent is stopped with its
/// whole process group, so its connection to the model server closes and the
/// model is free again.
#[cfg(unix)] // relies on POSIX process groups and signals
#[tokio::test]
#[serial]
async fn stopping_an_acp_agent_frees_the_model_it_was_talking_to() {
    for stop in [Stop::Kill, Stop::Cancel, Stop::Drop] {
        let ollama = SimulatedOllama::start(vec![Generation::Endless, Generation::Quick]).await;
        let project = tempfile::tempdir().unwrap();
        let cancel = tokio_util::sync::CancellationToken::new();
        let mut running = start_acp_agent(
            AcpRun {
                mode: "hold_ollama",
                ollama_port: Some(ollama.port),
                cancel: Some(&cancel),
                ..Default::default()
            },
            &project,
        )
        .await;
        tokio::time::timeout(SETTLE, ollama.started.notified())
            .await
            .expect("the agent is talking to the model");

        match stop {
            Stop::Kill => running.kill().await,
            Stop::Cancel => cancel.cancel(),
            Stop::Drop => drop(running),
        }

        ollama.wait_abandoned(1).await;
        ollama.assert_next_request_is_served().await;
    }
}

/// DoD 1 for ACP, against the simulated Ollama — the incident itself. The agent
/// holds an open, mute connection to the model server; nothing on either side
/// would ever notice.
#[cfg(unix)] // relies on POSIX process groups and signals
#[tokio::test]
#[serial]
async fn an_acp_agent_stuck_on_a_mute_model_fails_the_run_and_frees_the_model() {
    let ollama = SimulatedOllama::start(vec![Generation::Mute, Generation::Quick]).await;
    let project = tempfile::tempdir().unwrap();
    let started = std::time::Instant::now();
    let mut running = start_acp_agent(
        AcpRun {
            mode: "hold_ollama",
            ollama_port: Some(ollama.port),
            idle: Some(Duration::from_secs(1)),
            ..Default::default()
        },
        &project,
    )
    .await;
    let prompted = std::time::Instant::now();

    let text = tokio::time::timeout(ROOMY, drain(&mut running))
        .await
        .expect("the silence ends the run");

    assert!(text.is_empty(), "the agent never said anything: {text:?}");
    // Python's start-up is no silence: the ceiling counts from the prompt.
    assert!(
        started.elapsed() >= Duration::from_secs(1) && prompted.elapsed() < SETTLE,
        "ended on the silence, without anyone killing it by hand: {:?} after the prompt",
        prompted.elapsed()
    );
    let status = running.child.wait().await.expect("lifeline");
    assert!(!status.success(), "a stalled agent is a failed run");
    let reason = running.captured_stderr_flushed().await.join("\n");
    assert!(
        reason.contains("Agent stalled (no output for 1s)"),
        "{reason}"
    );
    assert!(reason.contains("OpenCode sent no data for 1 s"), "{reason}");

    ollama.wait_abandoned(1).await;
    ollama.assert_next_request_is_served().await;
}

/// DoD 3 for ACP, without a network — the same stop, observed on a pipe that the
/// agent AND the helper it started both hold. The line closes only when the
/// whole process group is gone, which is what lets a model server notice.
#[cfg(unix)] // relies on POSIX process groups and signals
#[tokio::test]
#[serial]
async fn stopping_an_acp_agent_closes_every_connection_its_process_group_held() {
    for stop in [Stop::Kill, Stop::Cancel, Stop::Drop] {
        let line = AgentLine::open();
        let project = tempfile::tempdir().unwrap();
        let cancel = tokio_util::sync::CancellationToken::new();
        let mut running = start_acp_agent(
            AcpRun {
                mode: "hold_fd",
                line: Some(&line),
                cancel: Some(&cancel),
                ..Default::default()
            },
            &project,
        )
        .await;
        assert!(
            line.wait_for(LineState::Data, SETTLE).await,
            "{stop:?}: the agent is up and holds the line"
        );
        assert_eq!(line.state(), LineState::Quiet, "{stop:?}: still connected");

        match stop {
            Stop::Kill => running.kill().await,
            Stop::Cancel => cancel.cancel(),
            Stop::Drop => drop(running),
        }

        assert!(
            line.wait_for(LineState::Closed, SETTLE).await,
            "{stop:?}: the agent's connection is still open after the stop"
        );
    }
}

/// DoD 1 for ACP, without a network — the agent goes quiet while holding the
/// line. The run fails by itself, with its reason, and the line is released.
#[cfg(unix)] // relies on POSIX process groups and signals
#[tokio::test]
#[serial]
async fn an_acp_agent_that_goes_quiet_fails_the_run_and_releases_its_connection() {
    let line = AgentLine::open();
    let project = tempfile::tempdir().unwrap();
    let started = std::time::Instant::now();
    let mut running = start_acp_agent(
        AcpRun {
            mode: "hold_fd",
            line: Some(&line),
            idle: Some(Duration::from_secs(1)),
            ..Default::default()
        },
        &project,
    )
    .await;
    let prompted = std::time::Instant::now();

    let text = tokio::time::timeout(ROOMY, drain(&mut running))
        .await
        .expect("the silence ends the run");

    assert!(text.is_empty(), "{text:?}");
    // Python's start-up is no silence: the ceiling counts from the prompt.
    assert!(
        started.elapsed() >= Duration::from_secs(1) && prompted.elapsed() < SETTLE,
        "ended on the silence, nobody killed it by hand: {:?} after the prompt",
        prompted.elapsed()
    );
    assert!(!running.child.wait().await.expect("lifeline").success());
    let reason = running.captured_stderr_flushed().await.join("\n");
    assert!(
        reason.contains("Agent stalled (no output for 1s)"),
        "{reason}"
    );
    assert!(
        reason.contains("OpenCode sent no data for 1 s without ever sending a first token"),
        "{reason}"
    );
    assert!(reason.contains("ACP session opened"), "{reason}");
    assert!(reason.contains("waiting for the first reply"), "{reason}");
    assert!(
        crate::agents::idle_watchdog::is_stall_error(&reason),
        "a step's on_timeout routing recognises it: {reason}"
    );
    assert!(
        line.wait_for(LineState::Closed, SETTLE).await,
        "the stalled agent's connection must be released"
    );
}

/// DoD 2 for ACP — sixty-four thoughts, half a second apart, then the answer.
/// The answer is 32 s from the start and the only TEXT is at the very end: what
/// keeps the run alive against the delay is the thought frames, which carry
/// nothing to show and everything to prove.
#[cfg(unix)] // relies on POSIX process groups and signals
#[tokio::test]
#[serial]
async fn a_slow_but_living_acp_agent_is_not_cut() {
    let project = tempfile::tempdir().unwrap();
    let mut running = start_acp_agent(
        AcpRun {
            mode: "slow_alive",
            idle: Some(LIVING_IDLE),
            ..Default::default()
        },
        &project,
    )
    .await;

    let text = drain(&mut running).await;

    assert_eq!(text, "the answer", "{}", stderr_of(&running));
    let status = running.child.wait().await.expect("lifeline");
    let diagnostics = running.captured_stderr_flushed().await.join("\n");
    assert!(status.success(), "{diagnostics}");
    assert!(!diagnostics.contains("stalled"), "{diagnostics}");
}

// ─── ACP: the host's own behaviour, on a scripted transport ──────────────────

#[derive(Clone, Copy)]
enum Turn {
    /// `proofs` signs of life 100 ms apart, then nothing for ever.
    GoesSilent { proofs: usize },
    /// A model event, then a metadata update, then no further response.
    SilentAfterReply { text: bool },
    /// `beats` signs of life `gap` apart, then the answer and a normal end.
    Alive { beats: usize, gap: Duration },
    /// A tool call starts, stays silent for `busy` (no ACP frame at all, as a
    /// real tool run produces none), reaches a terminal update, then the turn
    /// answers normally. KT-932 follow-up — `busy` outlives the model's own
    /// delay but not the tool's own (much wider) bound.
    ToolThenAnswer { name: &'static str, busy: Duration },
    /// A tool call starts and never reaches a terminal update: only the
    /// tool's own bound can end the turn, and the reason must name it.
    ToolNeverEnds { name: &'static str },
    /// A tool call starts, ends quickly, and then the MODEL itself goes
    /// silent for ever: the model's own (narrower) delay must be what ends
    /// the turn this time, not the tool bound.
    ToolEndsThenModelGoesSilent { name: &'static str },
    /// `thoughts` reasoning events `gap` apart, then the answer.
    Thinks { thoughts: usize, gap: Duration },
}

struct ScriptedAcp {
    turn: Turn,
    cancelled: AtomicUsize,
    shut_down: AtomicUsize,
}

#[async_trait::async_trait]
impl crate::acp::AcpTransport for ScriptedAcp {
    async fn initialize(
        &self,
        _: crate::acp::AcpInitialize,
    ) -> Result<crate::acp::AcpNegotiatedCapabilities, crate::acp::AcpError> {
        use crate::acp::AcpCapability;
        Ok(crate::acp::AcpNegotiatedCapabilities {
            protocol_version: 1,
            capabilities: std::collections::BTreeSet::from([
                AcpCapability::Sessions,
                AcpCapability::Streaming,
                AcpCapability::Cancellation,
                AcpCapability::McpInjection,
            ]),
        })
    }

    async fn create_session(&self) -> Result<crate::acp::AcpSessionTarget, crate::acp::AcpError> {
        crate::acp::AcpSessionTarget::new(crate::acp::AcpAgent::OpenCode, "scripted-session")
    }

    async fn config_options(&self) -> Vec<crate::acp::AcpConfigOption> {
        Vec::new()
    }

    async fn set_config_option(
        &self,
        _: &crate::acp::AcpSessionTarget,
        _: &str,
        _: &str,
    ) -> Result<(), crate::acp::AcpError> {
        Ok(())
    }

    async fn resume_session(
        &self,
        _: &crate::acp::AcpSessionTarget,
    ) -> Result<(), crate::acp::AcpError> {
        Ok(())
    }

    async fn prompt(
        &self,
        _: &crate::acp::AcpSessionTarget,
        _: &str,
        events: mpsc::Sender<crate::acp::AcpSessionEvent>,
    ) -> Result<(), crate::acp::AcpError> {
        use crate::acp::AcpSessionEvent;
        match self.turn {
            Turn::SilentAfterReply { text } => {
                let event = if text {
                    AcpSessionEvent::TextDelta("private reply".into())
                } else {
                    AcpSessionEvent::Thought
                };
                events.send(event).await.unwrap();
                events.send(AcpSessionEvent::Activity).await.unwrap();
                std::future::pending().await
            }
            Turn::GoesSilent { proofs } => {
                for _ in 0..proofs {
                    events.send(AcpSessionEvent::Activity).await.unwrap();
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
                std::future::pending().await
            }
            Turn::Alive { beats, gap } => {
                for _ in 0..beats {
                    tokio::time::sleep(gap).await;
                    events.send(AcpSessionEvent::Activity).await.unwrap();
                }
                events
                    .send(AcpSessionEvent::TextDelta("the answer".into()))
                    .await
                    .unwrap();
                events.send(AcpSessionEvent::Completed).await.unwrap();
                Ok(())
            }
            Turn::Thinks { thoughts, gap } => {
                for _ in 0..thoughts {
                    tokio::time::sleep(gap).await;
                    events.send(AcpSessionEvent::Thought).await.unwrap();
                }
                events
                    .send(AcpSessionEvent::TextDelta("the answer".into()))
                    .await
                    .unwrap();
                events.send(AcpSessionEvent::Completed).await.unwrap();
                Ok(())
            }
            Turn::ToolThenAnswer { name, busy } => {
                events
                    .send(AcpSessionEvent::ToolCall {
                        id: None,
                        name: name.into(),
                    })
                    .await
                    .unwrap();
                tokio::time::sleep(busy).await;
                events
                    .send(AcpSessionEvent::ToolCallEnded { id: None })
                    .await
                    .unwrap();
                events
                    .send(AcpSessionEvent::TextDelta("the answer".into()))
                    .await
                    .unwrap();
                events.send(AcpSessionEvent::Completed).await.unwrap();
                Ok(())
            }
            Turn::ToolNeverEnds { name } => {
                events
                    .send(AcpSessionEvent::ToolCall {
                        id: None,
                        name: name.into(),
                    })
                    .await
                    .unwrap();
                std::future::pending().await
            }
            Turn::ToolEndsThenModelGoesSilent { name } => {
                events
                    .send(AcpSessionEvent::ToolCall {
                        id: None,
                        name: name.into(),
                    })
                    .await
                    .unwrap();
                tokio::time::sleep(Duration::from_millis(50)).await;
                events
                    .send(AcpSessionEvent::ToolCallEnded { id: None })
                    .await
                    .unwrap();
                std::future::pending().await
            }
        }
    }

    async fn cancel(&self, _: &crate::acp::AcpSessionTarget) -> Result<(), crate::acp::AcpError> {
        self.cancelled.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }

    async fn shutdown(&self) -> Result<(), crate::acp::AcpError> {
        self.shut_down.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
}

async fn start_scripted(
    turn: Turn,
    idle: Option<Duration>,
    cancel: Option<&tokio_util::sync::CancellationToken>,
) -> (AgentProcess, Arc<ScriptedAcp>) {
    let agent = Arc::new(ScriptedAcp {
        turn,
        cancelled: AtomicUsize::new(0),
        shut_down: AtomicUsize::new(0),
    });
    let project = tempfile::tempdir().unwrap();
    let tokens = crate::models::setup::TokensConfig {
        anthropic: None,
        openai: None,
        google: None,
        keys: Vec::new(),
        disabled_overrides: Vec::new(),
    };
    let _saved = crate::core::config::test_saved_access::set(&AgentType::OpenCode, true);
    let running = start_agent_with_config(AgentStartConfig {
        idle_timeout: idle,
        cancel_token: cancel.cloned(),
        test_acp_transport: Some(agent.clone()),
        full_access: true,
        access: crate::core::access_launch::native_step_access(&AgentType::OpenCode, true).as_ref(),
        ..AgentStartConfig::new(
            &AgentType::OpenCode,
            project.path().to_str().unwrap(),
            "think about it",
            &tokens,
            crate::agents::runner::RegisteredProjects::Known(Vec::new()),
        )
    })
    .await
    .expect("the ACP run starts");
    (running, agent)
}

async fn wait_until(what: &str, mut condition: impl FnMut() -> bool) {
    tokio::time::timeout(Duration::from_secs(5), async {
        while !condition() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("never happened: {what}"));
}

/// DoD 1 — a turn that stops producing anything is cancelled on the agent and
/// ends the run with the reason, nobody having to kill anything by hand.
#[tokio::test]
async fn a_silent_acp_turn_is_cancelled_and_fails_with_its_reason() {
    let started = std::time::Instant::now();
    let (mut running, agent) = start_scripted(
        Turn::GoesSilent { proofs: 2 },
        Some(Duration::from_secs(1)),
        None,
    )
    .await;

    let text = drain(&mut running).await;
    let silence = started.elapsed();

    assert!(text.is_empty());
    assert!(
        silence >= Duration::from_millis(900) && silence < Duration::from_secs(10),
        "{silence:?}"
    );
    let status = running.child.wait().await.expect("lifeline");
    assert!(!status.success(), "a stalled turn is a failed run");
    let reason = running.captured_stderr_flushed().await.join("\n");
    assert!(
        reason.contains("Agent stalled (no output for 1s)"),
        "{reason}"
    );
    assert!(
        reason.contains("OpenCode sent no data for 1 s after 2 event(s)"),
        "{reason}"
    );
    assert!(reason.contains("waiting for the first reply"), "{reason}");
    assert_eq!(
        agent.cancelled.load(Ordering::SeqCst),
        1,
        "the session was cancelled"
    );
    assert_eq!(
        agent.shut_down.load(Ordering::SeqCst),
        1,
        "and the agent shut down, which is what closes its connection to the model"
    );
}

#[tokio::test(start_paused = true)]
async fn opencode_stall_reports_the_last_reply_stage_without_its_contents() {
    for (text, stage) in [
        (false, "after a reasoning update"),
        (true, "waiting for the rest of the reply"),
    ] {
        let (mut run, _) = start_scripted(
            Turn::SilentAfterReply { text },
            Some(Duration::from_secs(300)),
            None,
        )
        .await;
        let answer = drain(&mut run).await;
        assert_eq!(answer.is_empty(), !text);
        assert!(!run.child.wait().await.unwrap().success());
        let captured = run.captured_stderr_flushed().await;
        let reason = captured
            .iter()
            .find(|line| crate::agents::idle_watchdog::is_stall_reason(line))
            .unwrap();
        assert!(reason.contains("no output for 300s"), "{reason}");
        assert!(reason.contains(stage), "{reason}");
        assert!(!reason.contains("private reply"), "{reason}");
    }
}

/// DoD 2 — six signs of life 400 ms apart: 2.4 s against a 1 s delay. A budget on
/// the whole turn would have cut it; each sign restarts the silence instead.
#[tokio::test]
async fn a_living_acp_turn_is_not_cut_however_long_it_takes() {
    let (mut running, agent) = start_scripted(
        Turn::Alive {
            beats: 6,
            gap: Duration::from_millis(400),
        },
        Some(Duration::from_secs(1)),
        None,
    )
    .await;

    assert_eq!(drain(&mut running).await, "the answer");
    assert!(running.child.wait().await.expect("lifeline").success());
    assert!(!running
        .captured_stderr_flushed()
        .await
        .join("\n")
        .contains("stalled"));
    assert_eq!(agent.cancelled.load(Ordering::SeqCst), 0);
}

/// DoD 3 — a stop of any kind reaches the agent as a session cancel followed by
/// its shutdown, so the generation does not outlive the run.
#[tokio::test]
async fn stopping_an_acp_turn_cancels_the_session_and_shuts_the_agent_down() {
    for stop in [Stop::Kill, Stop::Cancel, Stop::Drop] {
        let cancel = tokio_util::sync::CancellationToken::new();
        let (mut running, agent) =
            start_scripted(Turn::GoesSilent { proofs: 1 }, None, Some(&cancel)).await;
        tokio::time::sleep(Duration::from_millis(50)).await;

        match stop {
            Stop::Kill => running.kill().await,
            Stop::Cancel => cancel.cancel(),
            Stop::Drop => drop(running),
        }

        wait_until(&format!("{stop:?}: the agent shut down"), || {
            agent.shut_down.load(Ordering::SeqCst) == 1
        })
        .await;
        assert_eq!(
            agent.cancelled.load(Ordering::SeqCst),
            1,
            "{stop:?}: the session was cancelled before the shutdown"
        );
    }
}

// ─── ACP: a long tool call is not mistaken for a dead model ──────────────────
//
// Review follow-up on KT-932 — OpenCode running `cargo test` or a 20-minute
// build emits no ACP frame for the whole run. Judging that silence by the
// model's own (much shorter) inactivity delay cut a healthy run. While a tool
// call is open, the watchdog now measures silence against the tool's own,
// much wider bound instead, and hands the clock back to the model the moment
// a terminal update closes it.

/// (a) — a tool call in progress longer than the model's own delay is not cut.
#[tokio::test(start_paused = true)]
async fn a_long_silent_acp_tool_call_is_not_mistaken_for_a_dead_model() {
    let model_idle = Duration::from_secs(60);
    let (mut running, agent) = start_scripted(
        Turn::ToolThenAnswer {
            name: "cargo test",
            // 5 minutes: longer than the 1-minute model delay, well inside
            // the 8-minute tool bound it scales to.
            busy: Duration::from_secs(5 * 60),
        },
        Some(model_idle),
        None,
    )
    .await;

    assert_eq!(drain(&mut running).await, "the answer");
    assert!(
        running.child.wait().await.expect("lifeline").success(),
        "{}",
        running.captured_stderr_flushed().await.join("\n")
    );
    assert!(!running
        .captured_stderr_flushed()
        .await
        .join("\n")
        .contains("stalled"));
    assert_eq!(agent.cancelled.load(Ordering::SeqCst), 0);
}

/// (b) — once the tool call has ended, the model's own delay applies again: a
/// model that then stays silent is still cut, with its usual (model-silence)
/// reason, not the tool bound and not naming the finished tool.
#[tokio::test(start_paused = true)]
async fn the_model_delay_resumes_once_the_tool_call_has_ended() {
    let started = tokio::time::Instant::now();
    let (mut running, agent) = start_scripted(
        Turn::ToolEndsThenModelGoesSilent { name: "cargo test" },
        Some(Duration::from_secs(60)),
        None,
    )
    .await;

    let text = drain(&mut running).await;
    let silence = started.elapsed();

    assert!(text.is_empty());
    // Cut on the MODEL's 60s delay, not the much wider (8 min) tool bound the
    // 50ms-long tool call never came close to needing.
    assert_eq!(silence, Duration::from_secs(60) + Duration::from_millis(50));
    let status = running.child.wait().await.expect("lifeline");
    assert!(!status.success(), "a model gone silent is a failed run");
    let captured = running.captured_stderr_flushed().await.join("\n");
    // The `[acp-tool]cargo test` marker line is the tool call itself being
    // reported for display — it legitimately names the tool it ran, even
    // though that tool finished cleanly. What must NOT name it is the stall
    // reason line.
    let reason = captured
        .lines()
        .find(|line| crate::agents::idle_watchdog::is_stall_reason(line))
        .unwrap_or_else(|| panic!("no stall reason in: {captured}"));
    assert!(
        reason.contains("Agent stalled (no output for 60s)"),
        "{reason}"
    );
    assert!(
        reason.contains("OpenCode sent no data for 1 min"),
        "{reason}"
    );
    assert!(
        reason.contains("waiting for a reply after a tool ended"),
        "{reason}"
    );
    assert!(
        !reason.contains("cargo test"),
        "the tool had already finished, the model's own stall must not blame it: {reason}"
    );
    assert!(
        crate::agents::idle_watchdog::is_stall_error(reason),
        "a step's on_timeout routing still recognises it: {reason}"
    );
    assert_eq!(agent.cancelled.load(Ordering::SeqCst), 1);
}

/// (c) — a tool call that never reaches a terminal update is still bounded,
/// just by its own, much wider limit, and the failure names the tool.
#[tokio::test(start_paused = true)]
async fn a_tool_call_that_never_ends_is_cut_by_its_own_bound_and_names_it() {
    let started = tokio::time::Instant::now();
    let model_idle = Duration::from_secs(60);
    let tool_bound = crate::agents::idle_watchdog::tool_execution_timeout(model_idle);
    assert_eq!(
        tool_bound,
        Duration::from_secs(8 * 60),
        "sanity: 8x the model delay"
    );
    let (mut running, agent) = start_scripted(
        Turn::ToolNeverEnds { name: "cargo test" },
        Some(model_idle),
        None,
    )
    .await;

    let text = drain(&mut running).await;
    let silence = started.elapsed();

    assert!(text.is_empty());
    assert_eq!(
        silence, tool_bound,
        "the model's 60s delay never applied while the tool was open"
    );
    let status = running.child.wait().await.expect("lifeline");
    assert!(!status.success(), "a hung tool call is a failed run");
    let reason = running.captured_stderr_flushed().await.join("\n");
    assert!(
        reason.contains("Agent stalled (no output for 480s)"),
        "{reason}"
    );
    assert!(
        reason.contains(r#"OpenCode's "cargo test" tool call"#),
        "the reason names the tool, not the model: {reason}"
    );
    assert!(
        crate::agents::idle_watchdog::is_stall_error(&reason),
        "a step's on_timeout routing still recognises it: {reason}"
    );
    assert_eq!(agent.cancelled.load(Ordering::SeqCst), 1);
}

// ─── KT-1108: the HTTP transport's live progress ────────────────────────────
//
// Every phase is observed while the fake server or tool is held by a gate the
// test opens itself: no assertion depends on a timing window.

/// Starts a native Ollama run reporting to `progress`, in its own task so the
/// test can look at the progress while the start still waits for headers.
fn spawn_with_progress(
    base: &str,
    idle: Duration,
    executor: Option<Arc<dyn crate::agents::tools::ToolExecutor>>,
    progress: &crate::agents::run_progress::RunProgress,
) -> tokio::task::JoinHandle<Result<AgentProcess, String>> {
    let base = base.to_owned();
    let progress = progress.clone();
    tokio::spawn(async move {
        start_ollama_http_with_idle(
            &AgentType::Ollama,
            None,
            "think about it",
            "",
            "sim-model",
            None,
            Some(&base),
            None,
            executor,
            None,
            None,
            false,
            None,
            None,
            None,
            None,
            Some(idle),
            None,
            None,
            Some(progress),
        )
        .await
    })
}

async fn until_progress(
    progress: &crate::agents::run_progress::RunProgress,
    what: &str,
    mut condition: impl FnMut(&crate::models::AgentRunProgress) -> bool,
) -> crate::models::AgentRunProgress {
    tokio::time::timeout(HTTP_IDLE, async {
        loop {
            let snapshot = progress.snapshot();
            if condition(&snapshot) {
                return snapshot;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("never happened: {what}"))
}

/// A tool held until the test opens its gate.
struct GatedTool {
    gate: Arc<Notify>,
}

#[async_trait::async_trait]
impl crate::agents::tools::ToolExecutor for GatedTool {
    fn catalogue(&self) -> Vec<serde_json::Value> {
        vec![serde_json::json!({
            "type": "function",
            "function": {
                "name": "slow_tool",
                "description": "Takes a while, like a build or a test run.",
                "parameters": {"type": "object", "properties": {}},
            },
        })]
    }

    async fn execute(
        &self,
        call: &crate::agents::tools::ToolCall,
    ) -> crate::agents::tools::ToolOutcome {
        self.gate.notified().await;
        crate::agents::tools::ToolOutcome {
            call: call.clone(),
            content: serde_json::json!({"ok": true}),
            ok: true,
        }
    }
}

/// The request budget of the gated runs, shown on their progress. The test
/// opens each gate itself, and waits for a phase as long as the request would:
/// a loaded host took more than 30 s to reach one (KT-2389).
const HTTP_IDLE_MS: u32 = 120_000;
const HTTP_IDLE: Duration = Duration::from_millis(HTTP_IDLE_MS as u64);

/// Before the response headers come, the bubble already waits for the model,
/// with the first-token deadline the transport enforces.
#[tokio::test]
#[serial]
async fn http_progress_waits_for_the_model_with_its_deadline_before_the_headers() {
    use crate::models::AgentRunPhase;
    let ollama = SimulatedOllama::start(vec![Generation::HeldThenQuick]).await;
    let progress = crate::agents::run_progress::RunProgress::new();
    let start = spawn_with_progress(&ollama.base, HTTP_IDLE, None, &progress);

    let waiting = until_progress(&progress, "waiting for the model", |p| {
        p.phase == AgentRunPhase::WaitingModel
    })
    .await;
    assert!(!start.is_finished(), "the server holds its headers");
    assert_eq!(waiting.idle_limit_ms, Some(HTTP_IDLE_MS));
    assert_eq!(
        waiting.timeline.iter().map(|m| m.phase).collect::<Vec<_>>(),
        vec![AgentRunPhase::Preparing, AgentRunPhase::WaitingModel]
    );

    ollama.gate.notify_one();
    let mut running = start.await.unwrap().expect("the run starts");
    drain(&mut running).await;
    assert!(running.child.wait().await.unwrap().success());
    assert_eq!(progress.snapshot().phase, AgentRunPhase::Responding);
}

/// Reasoning with no text is activity: the bubble shows it as such and its
/// silence restarts with it; its text never travels.
#[tokio::test]
#[serial]
async fn http_progress_shows_reasoning_only_chunks_as_activity() {
    use crate::models::AgentRunPhase;
    let ollama = SimulatedOllama::start(vec![Generation::ThinksUntilReleased]).await;
    let progress = crate::agents::run_progress::RunProgress::new();
    let mut running = spawn_with_progress(&ollama.base, HTTP_IDLE, None, &progress)
        .await
        .unwrap()
        .expect("the run starts");

    let thinking = until_progress(&progress, "thinking", |p| {
        p.phase == AgentRunPhase::Thinking
    })
    .await;
    assert!(
        thinking.silent_ms <= thinking.phase_ms,
        "the reasoning chunk restarted the silence: {thinking:?}"
    );
    assert!(!serde_json::to_string(&thinking)
        .unwrap()
        .contains("secret-plan"));

    // A streamed run bounds its own silences: the consumer's text timer stands down.
    assert!(running.activity_watched());
    ollama.gate.notify_one();
    assert!(drain(&mut running).await.contains("ok"));
    assert!(running.child.wait().await.unwrap().success());
    let frame = serde_json::to_string(&progress.snapshot()).unwrap();
    assert!(!frame.contains("secret-plan"), "{frame}");
}

/// A transport failure *before* any response is different from a
/// generation that already started and then lost its stream.
#[tokio::test]
async fn a_disconnected_post_after_a_tool_resends_only_the_model_request() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let serving = tokio::spawn(async move {
        let mut requests = Vec::new();
        for n in 0..3 {
            let (socket, _) = listener.accept().await.unwrap();
            let (mut read, mut write) = socket.into_split();
            let (path, body) = read_request_body(&mut read).await.unwrap();
            assert_eq!(path, "/v1/chat/completions");
            requests.push(body);
            if n == 1 {
                let stream = read.reunite(write).unwrap();
                stream.set_zero_linger().unwrap();
                drop(stream);
                continue;
            }
            let frame = if n == 0 {
                r#"{"choices":[{"index":0,"delta":{"tool_calls":[{"index":0,"id":"once","function":{"name":"slow_tool","arguments":"{}"}}]}}]}"#
            } else {
                r#"{"choices":[{"index":0,"delta":{"content":"finished"}}]}"#
            };
            let content = format!("data: {frame}\n\ndata: [DONE]\n\n");
            let reply = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{content}",content.len());
            write.write_all(reply.as_bytes()).await.unwrap();
            write.shutdown().await.unwrap();
        }
        requests
    });
    let progress = crate::agents::run_progress::RunProgress::new();
    let gate = Arc::new(Notify::new());
    gate.notify_one();
    let mut process = start_ollama_http_with_idle(
        &AgentType::LiteLlm,
        None,
        "hello",
        "",
        "model",
        None,
        Some(&base),
        None,
        Some(Arc::new(GatedTool { gate })),
        None,
        None,
        true,
        None,
        None,
        None,
        None,
        Some(SETTLE),
        None,
        None,
        Some(progress.clone()),
    )
    .await
    .unwrap();
    let mut answer = String::new();
    tokio::time::timeout(SETTLE, async {
        while let Some(chunk) = process.next_line().await {
            answer.push_str(&chunk);
        }
    })
    .await
    .expect("a second tool execution would wait for a second permit");
    assert!(
        process.child.wait().await.unwrap().success(),
        "{:?}",
        process.captured_stderr()
    );
    assert_eq!(answer, "finished");
    let requests = serving.await.unwrap();
    assert_eq!(requests[1], requests[2]);
    assert!(String::from_utf8_lossy(&requests[1]).contains("\"role\":\"tool\""));
    assert_eq!(progress.snapshot().tool_calls, 1);
}

/// A Kronn tool shows while it runs, by category, with no inactivity bound;
/// once it is done the bubble waits for the model's next answer, with that
/// request's own deadline.
#[tokio::test]
#[serial]
async fn http_progress_shows_a_tool_while_it_runs_then_the_wait_for_the_next_answer() {
    use crate::models::{ActivityCategory, AgentRunPhase};
    let ollama = SimulatedOllama::start(vec![
        Generation::ToolCall { tool: "slow_tool" },
        Generation::HeldThenQuick,
    ])
    .await;
    let progress = crate::agents::run_progress::RunProgress::new();
    let tool_gate = Arc::new(Notify::new());
    let executor: Arc<dyn crate::agents::tools::ToolExecutor> = Arc::new(GatedTool {
        gate: tool_gate.clone(),
    });
    let mut running = spawn_with_progress(&ollama.base, HTTP_IDLE, Some(executor), &progress)
        .await
        .unwrap()
        .expect("the run starts");

    let busy = until_progress(&progress, "the tool", |p| p.phase == AgentRunPhase::Tool).await;
    assert_eq!(busy.tool_calls, 1);
    assert_eq!(busy.activity[0].category, ActivityCategory::Other);
    assert_eq!(
        busy.idle_limit_ms, None,
        "no countdown while Kronn runs the tool"
    );
    assert!(!serde_json::to_string(&busy).unwrap().contains("slow_tool"));

    tool_gate.notify_one();
    let next = until_progress(&progress, "the next answer", |p| {
        p.phase == AgentRunPhase::WaitingNextAnswer
    })
    .await;
    assert_eq!(next.idle_limit_ms, Some(HTTP_IDLE_MS));
    assert_eq!(
        next.timeline.last().map(|m| m.phase),
        Some(AgentRunPhase::WaitingModel),
        "the startup steps are not reopened"
    );

    ollama.gate.notify_one();
    drain(&mut running).await;
    assert!(running.child.wait().await.unwrap().success());
    assert_eq!(progress.snapshot().phase, AgentRunPhase::Responding);
}

/// A transient failure: the backoff runs with no idle countdown, then the retry
/// has its own fresh deadline.
#[tokio::test]
#[serial]
async fn http_progress_gives_each_attempt_its_own_deadline() {
    use crate::models::AgentRunPhase;
    let ollama =
        SimulatedOllama::start(vec![Generation::Unavailable, Generation::HeldThenQuick]).await;
    let progress = crate::agents::run_progress::RunProgress::new();
    let start = spawn_with_progress(&ollama.base, HTTP_IDLE, None, &progress);

    // Held on the second attempt: the backoff is behind it.
    until_progress(&progress, "the retry", |_| {
        progress
            .history()
            .iter()
            .filter(|entry| entry.limit_ms.is_none())
            .count()
            >= 1
    })
    .await;
    let retry = until_progress(&progress, "the retry's wait", |p| {
        p.phase == AgentRunPhase::WaitingModel && p.idle_limit_ms == Some(HTTP_IDLE_MS)
    })
    .await;
    assert!(retry.silent_ms < HTTP_IDLE_MS);
    let limits: Vec<Option<u32>> = progress
        .history()
        .into_iter()
        .filter(|entry| entry.phase == AgentRunPhase::WaitingModel)
        .map(|entry| entry.limit_ms)
        .collect();
    assert_eq!(
        limits,
        vec![Some(HTTP_IDLE_MS), None, Some(HTTP_IDLE_MS)],
        "first attempt, backoff, second attempt"
    );

    ollama.gate.notify_one();
    let mut running = start.await.unwrap().expect("the retry starts the run");
    drain(&mut running).await;
    assert!(running.child.wait().await.unwrap().success());
}

#[test]
fn retry_after_accepts_http_dates_and_cannot_reset_the_retry_budget() {
    let mut headers = reqwest::header::HeaderMap::new();
    let when = chrono::Utc::now() + chrono::Duration::seconds(70);
    headers.insert(
        reqwest::header::RETRY_AFTER,
        when.format("%a, %d %b %Y %H:%M:%S GMT")
            .to_string()
            .parse()
            .unwrap(),
    );
    let delay = retry_after(&headers).unwrap();
    assert!((60..=70).contains(&delay.as_secs()));
    headers.insert(reqwest::header::RETRY_AFTER, "invalid".parse().unwrap());
    assert_eq!(retry_after(&headers), None);
    let mut deadline = Some(tokio::time::Instant::now() + Duration::from_secs(60));
    let original = deadline;
    assert!(!retry_fits(&mut deadline, Duration::from_secs(120)));
    assert_eq!(deadline, original);
    assert!(retry_fits(&mut deadline, Duration::from_secs(2)));
}

/// A model that goes silent mid-answer, or never answers, is stopped for
/// inactivity, and the bubble says so.
#[tokio::test]
#[serial]
async fn http_progress_ends_in_an_idle_stop_on_silence() {
    use crate::models::AgentRunStop;
    let ollama =
        SimulatedOllama::start(vec![Generation::Dies { chunks: 1 }, Generation::Mute]).await;

    let progress = crate::agents::run_progress::RunProgress::new();
    let mut running =
        spawn_with_progress(&ollama.base, Duration::from_millis(500), None, &progress)
            .await
            .unwrap()
            .expect("the run starts");
    drain(&mut running).await;
    assert!(!running.child.wait().await.unwrap().success());
    assert_eq!(progress.snapshot().stopped, Some(AgentRunStop::Idle));

    let mute = crate::agents::run_progress::RunProgress::new();
    let error = spawn_with_progress(&ollama.base, Duration::from_millis(500), None, &mute)
        .await
        .unwrap()
        .err()
        .expect("no headers, no run");
    assert!(
        error.contains("without ever sending a first token"),
        "{error}"
    );
    assert_eq!(mute.snapshot().stopped, Some(AgentRunStop::Idle));
}

/// The headers come late: reading the body has a whole new bound, and the
/// bubble shows that one, not what was left of the request's.
#[tokio::test]
#[serial]
async fn http_progress_restarts_the_deadline_when_the_headers_come() {
    use crate::models::AgentRunPhase;
    let ollama = SimulatedOllama::start(vec![Generation::HeldHeadersThenHeldBody]).await;
    let progress = crate::agents::run_progress::RunProgress::new();
    let start = spawn_with_progress(&ollama.base, HTTP_IDLE, None, &progress);

    // Held before its headers: the request's bound is published.
    until_progress(&progress, "the request's wait", |p| {
        p.phase == AgentRunPhase::WaitingModel
    })
    .await;
    let recorded = progress.history().len();
    ollama.gate.notify_one();
    let mut running = start.await.unwrap().expect("the headers came");
    // What the headers recorded, read from the update itself, not from a clock.
    let at_headers: Vec<_> = progress.history()[recorded..].to_vec();
    assert!(
        at_headers
            .iter()
            .any(|entry| entry.phase == AgentRunPhase::WaitingModel
                && entry.limit_ms == Some(HTTP_IDLE_MS)
                && entry.silence_restarted),
        "the body's bound, published with a restarted silence: {at_headers:?}"
    );
    assert_eq!(progress.snapshot().idle_limit_ms, Some(HTTP_IDLE_MS));

    ollama.gate.notify_one();
    drain(&mut running).await;
    assert!(running.child.wait().await.unwrap().success());
}

// ─── KT-2462 — a transport failure names what ended it ───

/// What a raw-socket provider does with each request it reads.
#[derive(Clone, Copy)]
enum Peer {
    /// Keeps the connection open and never answers.
    Stall,
    /// Resets the connection.
    Reset,
}

async fn peer(mode: Peer) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let base = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        let mut held = Vec::new();
        while let Ok((stream, _)) = listener.accept().await {
            let (mut read, write) = stream.into_split();
            read_request(&mut read).await;
            let stream = read.reunite(write).expect("same stream");
            match mode {
                Peer::Stall => held.push(stream),
                Peer::Reset => {
                    stream.set_zero_linger().expect("zero linger");
                    drop(stream);
                }
            }
        }
    });
    base
}

/// The run's failure message after every attempt on `base` failed, and the
/// number of attempts.
async fn transport_failure(base: &str, timeout: Duration) -> (String, usize) {
    let client = reqwest::Client::builder()
        .timeout(timeout)
        .connect_timeout(Duration::from_secs(5))
        .build()
        .unwrap();
    let stderr = Arc::new(Mutex::new(Vec::new()));
    let body = serde_json::json!({ "model": "m", "stream": false });
    let failure = send_http_agent_request(
        &client,
        &format!("{base}/v1/chat/completions"),
        &body,
        Some("sk-kt-2462"),
        "LiteLLM",
        1,
        HTTP_PROVIDER_MAX_ATTEMPTS,
        true,
        &stderr,
        HTTP_IDLE,
        None,
    )
    .await
    .expect_err("the request fails");
    let message = format_provider_failure("LiteLLM", base, &failure, "");
    for secret in ["sk-kt-2462", "/v1/chat/completions"] {
        assert!(!message.contains(secret), "{message}");
    }
    (message, failure.attempts)
}

// ─── KT-2633: a workflow step's stream has a silence limit, no total one ─────

/// Four times [`TOTAL`] of steady tokens.
const LONGER_THAN_TOTAL: Generation = Generation::Alive {
    first_after: Duration::from_millis(100),
    every: Duration::from_millis(500),
    chunks: 16,
};
const TOTAL: Duration = Duration::from_secs(2);

/// Text, success and stderr of one run whose total limit is [`TOTAL`].
async fn run_with_total(
    until_silent: bool,
    format: Option<&serde_json::Value>,
) -> Result<(String, bool, String), String> {
    let ollama = SimulatedOllama::start(vec![LONGER_THAN_TOTAL]).await;
    let mut running = start_ollama_http_with_idle(
        &AgentType::Ollama,
        None,
        "think about it",
        "",
        "sim-model",
        format,
        Some(&ollama.base),
        None,
        None,
        None,
        Some(TOTAL),
        until_silent,
        None,
        None,
        None,
        None,
        Some(LIVING_IDLE),
        None,
        None,
        None,
    )
    .await?;
    let text = drain(&mut running).await;
    let success = running.child.wait().await.expect("lifeline").success();
    Ok((text, success, stderr_of(&running)))
}

#[tokio::test]
#[serial]
async fn a_stream_bounded_by_silence_outlives_the_total_limit() {
    let whole = (0..16).map(|i| format!("tok{i}")).collect::<String>();
    let (text, success, stderr) = run_with_total(true, None).await.expect("the run starts");
    assert_eq!(text, whole, "{stderr}");
    assert!(success, "{stderr}");

    // A caller that keeps a total limit (a discussion) is still cut by it.
    let (text, success, _) = run_with_total(false, None).await.expect("the run starts");
    assert!(!success && text.len() < whole.len(), "{text}");
}

#[tokio::test]
#[serial]
async fn a_request_that_is_not_streamed_has_a_total_limit_unless_silence_bounds_it() {
    let schema = serde_json::json!({"type": "object"});
    let (_, success, stderr) = run_with_total(true, Some(&schema))
        .await
        .expect("the run starts");
    assert!(success, "{stderr}");
    // Cut before or after the headers, depending on where the limit falls.
    if let Ok((_, success, stderr)) = run_with_total(false, Some(&schema)).await {
        assert!(!success, "{stderr}");
    }
}

/// A 503 whose body starts, then never ends.
#[tokio::test]
async fn an_error_reply_that_hangs_keeps_its_status_and_its_retries() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let base = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        let mut held = Vec::new();
        while let Ok((stream, _)) = listener.accept().await {
            let (mut read, mut write) = stream.into_split();
            read_request(&mut read).await;
            let _ = write
                .write_all(b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 100\r\n\r\nbusy")
                .await;
            held.push((read, write));
        }
    });
    let client = reqwest::Client::builder().build().unwrap();
    let stderr = Arc::new(Mutex::new(Vec::new()));
    let failure = tokio::time::timeout(
        SETTLE,
        send_http_agent_request(
            &client,
            &base,
            &serde_json::json!({ "model": "m", "stream": true }),
            None,
            "LiteLLM",
            1,
            HTTP_PROVIDER_MAX_ATTEMPTS,
            true,
            &stderr,
            Duration::from_secs(3),
            None,
        ),
    )
    .await
    .expect("the hanging body is bounded")
    .expect_err("a 503 is a failure");
    assert_eq!(
        failure.status,
        Some(reqwest::StatusCode::SERVICE_UNAVAILABLE)
    );
    assert_eq!(failure.detail, "busy");
    assert_eq!(failure.attempts, HTTP_PROVIDER_MAX_ATTEMPTS);
}

#[tokio::test]
async fn an_error_reply_without_end_is_cut_at_its_size_limit() {
    let server = wiremock::MockServer::start().await;
    wiremock::Mock::given(wiremock::matchers::any())
        .respond_with(
            wiremock::ResponseTemplate::new(400)
                .set_body_string("x".repeat(ERROR_BODY_MAX_BYTES * 2)),
        )
        .mount(&server)
        .await;
    let response = reqwest::get(server.uri()).await.unwrap();
    let body = read_error_body(response, SETTLE).await;
    assert_eq!(body.len(), ERROR_BODY_MAX_BYTES);
}

/// Asserts `message` opens with `head`, then names each attempt's cause in
/// order. The waits are left out: a loaded machine makes them vary.
fn assert_attempts(message: &str, head: &str, causes: &[&str]) {
    let mut rest = message
        .strip_prefix(head)
        .unwrap_or_else(|| panic!("{head} missing: {message}"));
    for (index, cause) in causes.iter().enumerate() {
        let named = format!("attempt {}: {cause} after ", index + 1);
        let at = rest
            .find(&named)
            .unwrap_or_else(|| panic!("{named} missing: {message}"));
        rest = &rest[at + named.len()..];
    }
}

#[test]
fn a_wait_is_spoken_in_tenths_then_seconds_then_minutes() {
    for (waited, spoken) in [
        (Duration::from_millis(40), "0.0 s"),
        (Duration::from_millis(1_500), "1.5 s"),
        (Duration::from_secs(12), "12 s"),
        (Duration::from_secs(125), "2 min 5 s"),
    ] {
        assert_eq!(spoken_wait(waited), spoken);
    }
}

#[tokio::test]
async fn a_system_timeout_keeps_its_cause_without_blame_on_a_kronn_deadline() {
    // Inject an I/O failure through reqwest without waiting for a real socket timeout.
    let detail = "Operation timed out (os error 60)";
    let error = std::io::Error::new(std::io::ErrorKind::TimedOut, detail);
    let body = reqwest::Body::wrap_stream(futures::stream::iter([Err::<Vec<u8>, _>(error)]));
    let response = reqwest::Response::from(axum::http::Response::new(body));
    let error = response.bytes().await.unwrap_err();
    assert!(error.is_timeout());

    let attempt = TransportAttempt::new(1, error, Duration::from_secs(166));
    assert!(attempt.cause.connected());
    assert!(!attempt.retryable());
    let message = transport_failure_detail(&[attempt]);
    assert!(
        message.starts_with("the request timed out after 2 min 46 s"),
        "{message}"
    );
    assert!(message.contains(detail), "{message}");
}

#[test]
fn a_connection_timeout_does_not_name_the_timer_that_fired() {
    let cause = TransportCause::ConnectTimeout;
    assert!(!cause.connected());
    assert_eq!(cause.says(), "the connection attempt timed out");
}

#[tokio::test]
async fn a_request_the_server_holds_ends_on_kronns_own_timeout_without_a_retry() {
    let base = peer(Peer::Stall).await;
    let (message, attempts) = transport_failure(&base, Duration::from_millis(300)).await;
    assert_eq!(attempts, 1, "{message}");
    let expected =
        format!("LiteLLM request to {base} ended without an answer: the request timed out after ");
    assert!(message.starts_with(&expected), "{message}");
}

#[tokio::test]
async fn a_connection_the_server_resets_is_named_a_reset_not_unreachable() {
    let base = peer(Peer::Reset).await;
    let (message, attempts) = transport_failure(&base, Duration::from_secs(30)).await;
    assert_eq!(attempts, HTTP_PROVIDER_MAX_ATTEMPTS, "{message}");
    assert_attempts(
        &message,
        &format!("LiteLLM request to {base} ended without an answer after 3 attempts: "),
        &["the server reset the connection"; 3],
    );
}

#[tokio::test]
async fn a_refused_connection_is_still_unreachable() {
    let closed = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
    let base = format!("http://{}", closed.local_addr().unwrap());
    drop(closed);
    let (message, attempts) = transport_failure(&base, Duration::from_secs(30)).await;
    assert_eq!(attempts, HTTP_PROVIDER_MAX_ATTEMPTS, "{message}");
    assert_attempts(
        &message,
        &format!("LiteLLM unreachable at {base} after 3 attempts: "),
        &["the connection was refused"; 3],
    );
}

/// KT-2564 — transport failures first, then a final HTTP status: the message
/// keeps the status, names the earlier causes, and leaves the provider's body
/// whole for `provider_error_message`.
#[tokio::test]
async fn a_final_status_after_transport_failures_names_the_earlier_causes() {
    const BODY: &str = r#"{"error":{"message":"Model not found"}}"#;
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let base = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        let (stream, _) = listener.accept().await.expect("accept");
        let (mut read, write) = stream.into_split();
        read_request(&mut read).await;
        let stream = read.reunite(write).expect("same stream");
        stream.set_zero_linger().expect("zero linger");
        drop(stream);
        let (stream, _) = listener.accept().await.expect("accept");
        let (mut read, mut write) = stream.into_split();
        read_request(&mut read).await;
        let _ = write
            .write_all(
                format!(
                    "HTTP/1.1 404 Not Found\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{BODY}",
                    BODY.len()
                )
                .as_bytes(),
            )
            .await;
    });
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(30))
        .build()
        .unwrap();
    let stderr = Arc::new(Mutex::new(Vec::new()));
    let failure = send_http_agent_request(
        &client,
        &format!("{base}/v1/chat/completions"),
        &serde_json::json!({ "model": "m", "stream": false }),
        None,
        "LiteLLM",
        1,
        HTTP_PROVIDER_MAX_ATTEMPTS,
        true,
        &stderr,
        HTTP_IDLE,
        None,
    )
    .await
    .expect_err("the request fails");
    let message = format_provider_failure("LiteLLM", &base, &failure, "");
    assert!(
        message.starts_with("LiteLLM error 404 Not Found after 2 attempts: Earlier attempts: attempt 1: the server reset the connection after "),
        "{message}"
    );
    assert!(!message.contains("unreachable"), "{message}");
    assert!(
        message.ends_with(&format!(" Provider response: {BODY}")),
        "{message}"
    );
    assert_eq!(failure.detail, BODY);
    assert_eq!(
        provider_error_message(&failure.detail).as_deref(),
        Some("model not found")
    );
}

#[tokio::test]
async fn a_server_that_answered_once_is_not_reported_unreachable() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let base = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        let (stream, _) = listener.accept().await.expect("accept");
        // Closed before the answer: every later attempt is refused.
        drop(listener);
        let (mut read, mut write) = stream.into_split();
        read_request(&mut read).await;
        let _ = write
            .write_all(
                b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            )
            .await;
    });
    let (message, attempts) = transport_failure(&base, Duration::from_secs(30)).await;
    assert_eq!(attempts, HTTP_PROVIDER_MAX_ATTEMPTS, "{message}");
    assert!(!message.contains("unreachable"), "{message}");
    assert_attempts(
        &message,
        &format!("LiteLLM request to {base} ended without an answer after 3 attempts: "),
        &[
            "the server answered HTTP 503 Service Unavailable",
            "the connection was refused",
            "the connection was refused",
        ],
    );
}
