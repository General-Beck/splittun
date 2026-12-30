//! Opt-in integration test: real user systemd, temporary sleep processes and a
//! private fixture socket. No live policy, real desktop IDs or GUI launches.
use super::*;
use std::{
    io::{BufRead, BufReader, Write},
    os::unix::net::{UnixListener, UnixStream},
    time::Instant,
};

struct Cleanup(Vec<String>);
impl Drop for Cleanup {
    fn drop(&mut self) {
        let mut stop = user_command("/usr/bin/systemctl");
        stop.args(["--user", "stop"]);
        let base = PathBuf::from(format!("/run/user/{}/systemd/user", unsafe {
            libc::geteuid()
        }));
        for id in &self.0 {
            stop.arg(format!("splittun-{}.slice", slug(id)));
            for prefix in scope_prefixes(id, None, "/usr/bin/sleep") {
                let dir = base.join(format!("{prefix}.scope.d"));
                let _ = fs::remove_file(dir.join("50-splittun.conf"));
                let _ = fs::remove_dir(dir);
            }
        }
        let _ = stop.output();
        let _ = reload_scopes();
    }
}

#[test]
#[ignore = "requires a real systemd --user session"]
fn eight_parallel_logins() {
    let marker = "SPLITTUN_TEST_LOGIN_DIR";
    let Some(tmp) = env::var_os(marker) else {
        let tmp = env::temp_dir().join(format!("splittun-bench-{}", std::process::id()));
        fs::create_dir(&tmp).unwrap();
        let status = std::process::Command::new(env::current_exe().unwrap())
            .env(marker, &tmp)
            .env("XDG_CONFIG_HOME", tmp.join("cfg"))
            .env("XDG_DATA_HOME", tmp.join("data"))
            .args(["--ignored", "--nocapture", "eight_parallel_logins"])
            .status();
        fs::remove_dir_all(tmp).unwrap();
        assert!(status.unwrap().success());
        return;
    };
    let tmp = PathBuf::from(tmp);
    assert_eq!(crate::login::config_dir().unwrap(), tmp.join("cfg"));
    let dir = tmp.join("data/applications");
    fs::create_dir_all(&dir).unwrap();
    let ids: Vec<_> = (0..9)
        .map(|i| format!("stbench{}x{i}.desktop", std::process::id()))
        .collect();
    let _guard = Cleanup(ids.clone());
    let mut config = Config::default();
    for id in &ids {
        fs::write(
            dir.join(id),
            format!("[Desktop Entry]\nType=Application\nName={id}\nExec=/usr/bin/sleep 60\n"),
        )
        .unwrap();
        config.rules.push(Rule {
            name: id.clone(),
            enabled: true,
            kind: Kind::App,
            value: path_for(id),
            interface: "test0".into(),
            direct: vec![],
            group: None,
        });
    }
    let state = Status {
        failback: Default::default(),
        exits: Default::default(),
        exit_reasons: Default::default(),
        waiting: vec![],
        state: StateFile {
            revision: 1,
            draft: config.clone(),
            active: Some(config),
            cleanup_pending: false,
        },
        interfaces: vec![Interface {
            name: "test0".into(),
            kind: "test".into(),
            up: true,
            ipv4: vec!["192.0.2.1/24".into()],
            ipv6: vec![],
            default4: true,
            default6: false,
        }],
        installed: true,
        mode: "live".into(),
        warnings: vec![],
        networks: vec![],
    };
    let socket = tmp.join("test.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    let expected: BTreeSet<_> = ids[..8].iter().map(|id| path_for(id)).collect();
    let server = std::thread::spawn(move || {
        let mut confirmed = BTreeSet::new();
        for client in listener.incoming() {
            let mut client = client.unwrap();
            let mut line = String::new();
            if BufReader::new(&client).read_line(&mut line).unwrap() == 0 {
                break;
            }
            let answer = match serde_json::from_str::<Request>(&line).unwrap() {
                Request::Status => Response::Status(state.clone()),
                Request::Ready { path } => {
                    assert!(expected.contains(&path));
                    assert!(confirmed.insert(path));
                    Response::Ready
                }
                _ => panic!("unexpected RPC"),
            };
            writeln!(client, "{}", serde_json::to_string(&answer).unwrap()).unwrap();
        }
        assert_eq!(confirmed, expected);
    });
    crate::tray::set_autostart(true).unwrap();
    crate::login::set(&socket, &ids[..8], true).unwrap();
    let start = Instant::now();
    let error = crate::login::run(&socket).unwrap();
    let elapsed = start.elapsed();
    assert_eq!(error, None);
    assert!(!is_running(&ids[8], &path_for(&ids[8])));
    let mut times = Vec::new();
    for id in &ids[..8] {
        assert!(is_running(id, &path_for(id)));
        let out = user_command("/usr/bin/systemctl")
            .args([
                "--user",
                "show",
                "--property=ExecMainStartTimestampMonotonic",
                "--value",
            ])
            .arg(format!("splittun-run-{}-*.service", slug(id)))
            .output()
            .unwrap();
        let stamp = String::from_utf8(out.stdout)
            .unwrap()
            .trim()
            .parse::<u64>()
            .unwrap();
        assert_ne!(stamp, 0);
        times.push(stamp);
    }
    // The same selection with all apps running must not submit new launches.
    assert_eq!(crate::login::run(&socket).unwrap(), None);
    drop(UnixStream::connect(socket).unwrap());
    server.join().unwrap();
    let spread = times.iter().max().unwrap() - times.iter().min().unwrap();
    eprintln!(
        "8 systemd starts, spread {:.1} ms, login including verification {:.3} s",
        spread as f64 / 1000.0,
        elapsed.as_secs_f64()
    );
    assert!(spread < 4_000_000, "launches waited for one another");
}
