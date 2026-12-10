//! Stopping a real orphan port: a web server this test starts itself, found
//! with the real `lsof`. Nothing else on the machine is signalled.

use std::net::TcpListener;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use agentradar::actions::{self, RealProcesses, Refusal, Signal};
use agentradar::model::OrphanPort;
use agentradar::sources::ports::{self, Listener};

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .and_then(|l| l.local_addr())
        .map(|a| a.port())
        .expect("a free port")
}

#[test]
fn a_port_held_by_this_tests_server_is_checked_then_stopped() {
    let lsof = ports::locate(std::env::var_os("PATH").as_deref());
    let source = ports::Source::Lsof(lsof);
    if source.read(Duration::from_secs(5)).is_err() {
        eprintln!("lsof is not usable here; skipped");
        return;
    }
    let port = free_port();
    let Ok(mut server) = Command::new("python3")
        .args([
            "-m",
            "http.server",
            &port.to_string(),
            "--bind",
            "127.0.0.1",
        ])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    else {
        eprintln!("python3 is not installed; skipped");
        return;
    };

    // Wait for the server to listen.
    let deadline = Instant::now() + Duration::from_secs(10);
    let held: Listener = loop {
        let found = source
            .read(Duration::from_secs(5))
            .unwrap_or_default()
            .into_iter()
            .find(|l| l.port == port);
        if let Some(listener) = found {
            break listener;
        }
        if Instant::now() > deadline {
            let _ = server.kill();
            panic!("the test server never listened on {port}");
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    let orphan = |pid: u32| OrphanPort {
        port,
        pid,
        command: held.command.clone(),
        session_name: "demo-ended".to_string(),
        ended_at: 0,
    };
    let mut processes = RealProcesses::new().expect("process table");
    let listeners = source.read(Duration::from_secs(5)).unwrap();

    // The wrong process for the port: refused, and the server keeps running.
    assert_eq!(
        actions::stop_port(
            &mut processes,
            &listeners,
            &orphan(held.pid + 1),
            Signal::Term
        ),
        Err(Refusal::PortMoved)
    );
    assert_eq!(server.try_wait().unwrap(), None, "still running");

    assert_eq!(
        actions::stop_port(&mut processes, &listeners, &orphan(held.pid), Signal::Term),
        Ok(())
    );
    let deadline = Instant::now() + Duration::from_secs(10);
    while server.try_wait().unwrap().is_none() {
        if Instant::now() > deadline {
            let _ = server.kill();
            panic!("the server did not stop");
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}
