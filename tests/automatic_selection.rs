//! Pinned Xray automatic selection on loopback only: no TUN, DNS, or system routes.
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};
use std::thread;
use std::time::{Duration, Instant};
use whale::{
    config,
    model::{State, Subscription},
    profiles, runtime,
};

const UUID: &str = "11111111-1111-4111-8111-111111111111";
const PAYLOAD: &str = "whale-automatic-proxy";

fn automatic_state(dead_port: u16, good_port: u16) -> State {
    let mut state = State::default();
    let nodes = [(dead_port, "Unavailable"), (good_port, "Working")]
        .into_iter()
        .map(|(port, name)| {
            profiles::parse_uri(&format!(
                "vless://{UUID}@127.0.0.1:{port}?security=none#{name}"
            ))
            .unwrap()
        })
        .collect();
    state.subscriptions.insert(
        "local".into(),
        Subscription {
            nodes,
            interval: 43200,
            ..Default::default()
        },
    );
    state
        .rules
        .push(config::make_rule("cidr", "127.0.0.0/8", "proxy").unwrap());
    state
}

fn pinned_engine() -> Option<PathBuf> {
    let core = std::env::var_os("WHALE_TEST_CORE")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(".tools/xray"));
    if !core.is_file() {
        eprintln!("Pinned Xray absent; set WHALE_TEST_CORE to run automatic-selection integration");
        return None;
    }
    let version = runtime::command_output(
        Command::new(&core).arg("version"),
        Duration::from_secs(3),
        8192,
    )
    .unwrap();
    assert!(version.success);
    assert!(
        String::from_utf8_lossy(&version.stdout).starts_with("Xray 26.9.9 "),
        "automatic-selection contract requires pinned Xray 26.9.9"
    );
    Some(core)
}

struct Engine {
    child: Child,
    log: PathBuf,
}

impl Engine {
    fn start(core: &Path, config: &Value, path: &Path, port: u16) -> Self {
        assert!(
            config["inbounds"]
                .as_array()
                .unwrap()
                .iter()
                .all(|inbound| inbound["listen"] == "127.0.0.1" && inbound["protocol"] != "tun")
        );
        let log = path.with_extension("log");
        let mut config = config.clone();
        config["log"] = json!({"loglevel":"debug","error":log});
        std::fs::write(path, serde_json::to_vec(&config).unwrap()).unwrap();
        let child = Command::new(core)
            .args(["run", "-c"])
            .arg(path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let mut engine = Self { child, log };
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            assert!(
                engine.child.try_wait().unwrap().is_none(),
                "test Xray exited: {}",
                engine.diagnostic()
            );
            if TcpStream::connect(("127.0.0.1", port)).is_ok() {
                return engine;
            }
            assert!(
                Instant::now() < deadline,
                "test Xray did not listen: {}",
                engine.diagnostic()
            );
            thread::sleep(Duration::from_millis(20));
        }
    }

    fn diagnostic(&self) -> String {
        std::fs::read_to_string(&self.log).unwrap_or_default()
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

struct Origin {
    port: u16,
    probes: Arc<AtomicUsize>,
    allow_probes: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    thread: Option<thread::JoinHandle<()>>,
}

impl Origin {
    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        listener.set_nonblocking(true).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = Arc::clone(&stop);
        let probes = Arc::new(AtomicUsize::new(0));
        let observed = Arc::clone(&probes);
        let allow_probes = Arc::new(AtomicBool::new(true));
        let probe_gate = Arc::clone(&allow_probes);
        let thread = thread::spawn(move || {
            let mut workers = Vec::new();
            while !stopped.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((mut socket, _)) => {
                        let stopped = Arc::clone(&stopped);
                        let observed = Arc::clone(&observed);
                        let probe_gate = Arc::clone(&probe_gate);
                        workers.push(thread::spawn(move || {
                        socket
                            .set_read_timeout(Some(Duration::from_secs(1)))
                            .unwrap();
                        socket
                            .set_write_timeout(Some(Duration::from_secs(1)))
                            .unwrap();
                        let mut request = Vec::new();
                        let mut buffer = [0; 1024];
                        while request.len() < 8192 {
                            let count = socket.read(&mut buffer).unwrap_or(0);
                            if count == 0 {
                                break;
                            }
                            request.extend_from_slice(&buffer[..count]);
                            if request.windows(4).any(|end| end == b"\r\n\r\n") {
                                break;
                            }
                        }
                        let response = if request.starts_with(b"HEAD /probe ")
                            || request.starts_with(b"GET /probe ")
                        {
                            // A deliberately nonzero healthy probe distinguishes
                            // early fallback requests from ready balancer routing.
                            thread::sleep(Duration::from_millis(200));
                            while !probe_gate.load(Ordering::Relaxed)
                                && !stopped.load(Ordering::Relaxed)
                            {
                                thread::sleep(Duration::from_millis(5));
                            }
                            observed.fetch_add(1, Ordering::Relaxed);
                            "HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n".to_owned()
                        } else if request.starts_with(b"GET /payload ") {
                            format!(
                                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{PAYLOAD}",
                                PAYLOAD.len()
                            )
                        } else {
                            "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_owned()
                        };
                        let _ = socket.write_all(response.as_bytes());
                        }));
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(5));
                    }
                    Err(error) => panic!("loopback origin failed: {error}"),
                }
            }
            for worker in workers {
                worker.join().unwrap();
            }
        });
        Self {
            port,
            probes,
            allow_probes,
            stop,
            thread: Some(thread),
        }
    }
}

impl Drop for Origin {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn reserved_port() -> TcpListener {
    TcpListener::bind("127.0.0.1:0").unwrap()
}

fn balancer_info(core: &Path, socket: &Path) -> Value {
    let api = format!("--server=unix://{}", socket.display());
    let output = runtime::command_output(
        Command::new(core).args(["api", "bi", &api, "--timeout=1", "--json", "auto"]),
        Duration::from_secs(2),
        65536,
    )
    .unwrap();
    assert!(output.success, "test balancer API failed");
    serde_json::from_slice::<Value>(&output.stdout).unwrap()["balancer"].clone()
}

#[test]
fn generated_auto_selects_a_working_proxy_and_handoff_avoids_cold_fallback() {
    let Some(core) = pinned_engine() else { return };
    let directory = tempfile::Builder::new()
        .prefix("whale-auto-")
        .tempdir_in("/private/tmp")
        .unwrap();
    let origin = Origin::start();
    // Keep this socket reserved but never accept or reply. It is a deterministic
    // stalled proxy, including the fallback; no unbound-port reuse can revive it.
    let dead = reserved_port();
    let good = reserved_port();
    let client = reserved_port();
    let dead_port = dead.local_addr().unwrap().port();
    let good_port = good.local_addr().unwrap().port();
    let client_port = client.local_addr().unwrap().port();
    assert_ne!(client_port, u16::MAX);
    let state = automatic_state(dead_port, good_port);
    let tags: Vec<_> = state
        .nodes()
        .iter()
        .map(|n| format!("node-{}", n.id))
        .collect();
    let server_config = json!({
        "inbounds":[{"listen":"127.0.0.1","port":good_port,"protocol":"vless","settings":{"clients":[{"id":UUID}],"decryption":"none"}}],
        "outbounds":[{"protocol":"freedom","settings":{"finalRules":[{"action":"allow","network":"tcp","ip":["127.0.0.1/32"],"port":origin.port.to_string()}]}}]
    });
    drop(good);
    let server = Engine::start(
        &core,
        &server_config,
        &directory.path().join("server.json"),
        good_port,
    );
    let mut generated = config::generate(&state, "proxy", client_port).unwrap();
    // Replace only the probe destination and listener ports. Retain the generated
    // strategy and timing, including its complete startup observation behavior.
    let probe_url = json!(format!("http://127.0.0.1:{}/probe", origin.port));
    generated["observatory"]["probeURL"] = probe_url;
    generated["inbounds"].as_array_mut().unwrap().truncate(1);
    let socket = directory.path().join("api.sock");
    generated["api"] = json!({"tag":"whale-api","listen":socket,"services":["RoutingService"]});
    drop(client);
    let started = Instant::now();
    let client_engine = Engine::start(
        &core,
        &generated,
        &directory.path().join("client.json"),
        client_port,
    );
    let api = format!("--server=unix://{}", socket.display());
    let deadline = started + Duration::from_secs(8);
    loop {
        let info = runtime::command_output(
            Command::new(&core).args(["api", "bi", &api, "--timeout=1", "--json", "auto"]),
            Duration::from_secs(2),
            65536,
        )
        .unwrap();
        let body: Value = serde_json::from_slice(&info.stdout).unwrap_or(Value::Null);
        let balancer = &body["balancer"];
        // Same protocol and field alternatives consumed by runtime::actual_selection.
        let selected = balancer["principleTarget"]["tag"]
            .as_array()
            .or_else(|| balancer["principle_target"]["tag"].as_array());
        if selected.is_some_and(|tags_selected| tags_selected == &vec![json!(tags[1])]) {
            assert!(
                balancer["override"]["target"]
                    .as_str()
                    .is_none_or(str::is_empty)
            );
            break;
        }
        assert!(
            Instant::now() < deadline,
            "healthy node was not selected within readiness budget; API: {body}; engine: {}",
            client_engine.diagnostic()
        );
        thread::sleep(Duration::from_millis(40));
    }
    assert!(origin.probes.load(Ordering::Relaxed) > 0);
    eprintln!(
        "generated automatic selection: healthy node selected after {:?}",
        started.elapsed()
    );
    let proxy = reqwest::blocking::Client::builder()
        .no_proxy()
        .proxy(reqwest::Proxy::all(format!("socks5h://127.0.0.1:{client_port}")).unwrap())
        .pool_max_idle_per_host(0)
        .timeout(Duration::from_secs(3))
        .build()
        .unwrap();
    let url = format!("http://127.0.0.1:{}/payload", origin.port);
    assert_eq!(proxy.get(&url).send().unwrap().text().unwrap(), PAYLOAD);
    drop(client_engine);

    // Hold fresh observations until explicitly released. This makes the initial
    // fallback deterministic, independent of CPU speed or network scheduling.
    origin.allow_probes.store(false, Ordering::Relaxed);
    let restart = |name: &str, fallback: &str| {
        let reserved = reserved_port();
        let port = reserved.local_addr().unwrap().port();
        let mut config = generated.clone();
        config["inbounds"][0]["port"] = json!(port);
        config["api"]["listen"] = json!(directory.path().join(format!("{name}.sock")));
        config["routing"]["balancers"][0]["fallbackTag"] = json!(fallback);
        drop(reserved);
        let engine = Engine::start(
            &core,
            &config,
            &directory.path().join(format!("{name}.json")),
            port,
        );
        let http = reqwest::blocking::Client::builder()
            .no_proxy()
            .proxy(reqwest::Proxy::all(format!("socks5h://127.0.0.1:{port}")).unwrap())
            .pool_max_idle_per_host(0)
            .timeout(Duration::from_secs(2))
            .build()
            .unwrap();
        (engine, http)
    };
    let (cold_engine, cold) = restart("cold", &tags[0]);
    let cold_started = Instant::now();
    assert!(
        cold.get(&url).send().is_err(),
        "unmeasured dead fallback unexpectedly connected"
    );
    let cold_elapsed = cold_started.elapsed();
    drop(cold_engine);
    // tags[1] was obtained through a real successful API selection and proxy
    // request above, matching the preflight-to-final-engine handoff contract.
    let (_seeded_engine, seeded) = restart("seeded", &tags[1]);
    let seeded_started = Instant::now();
    assert_eq!(seeded.get(&url).send().unwrap().text().unwrap(), PAYLOAD);
    eprintln!(
        "controlled cold readiness: first dead-fallback request failed after {cold_elapsed:?}; handed-off healthy fallback succeeded after {:?}",
        seeded_started.elapsed()
    );
    // Keep auto enabled: the initial fallback is merely a bridge until the new
    // observer publishes its own results, never a fixed routing override.
    assert_eq!(state.selected, "auto");
    let seeded_socket = directory.path().join("seeded.sock");
    let before_observation = balancer_info(&core, &seeded_socket);
    assert!(
        before_observation["override"]["target"]
            .as_str()
            .is_none_or(str::is_empty)
    );
    assert!(
        before_observation["principleTarget"]["tag"]
            .as_array()
            .or_else(|| before_observation["principle_target"]["tag"].as_array())
            .is_none_or(|tags| tags.iter().all(|tag| tag == "")),
        "new observations unexpectedly bypassed the test gate"
    );
    origin.allow_probes.store(true, Ordering::Relaxed);
    let observation_deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let current = balancer_info(&core, &seeded_socket);
        if current["principleTarget"]["tag"][0] == tags[1]
            || current["principle_target"]["tag"][0] == tags[1]
        {
            break;
        }
        assert!(
            Instant::now() < observation_deadline,
            "automatic observation did not resume after handoff"
        );
        thread::sleep(Duration::from_millis(20));
    }
    drop(server);
    assert!(
        seeded.get(&url).send().is_err(),
        "traffic bypassed the selected proxy"
    );
    let direct = reqwest::blocking::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(1))
        .build()
        .unwrap();
    assert_eq!(
        direct.get(&url).send().unwrap().text().unwrap(),
        PAYLOAD,
        "origin must remain healthy after proxy shutdown"
    );
}
