//! A real server, Samba's, started for a test. (The app's tests use it too.)
#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

pub const PASSWORD: &str = "hunter2 ß";

pub struct Samba {
    pub dir: tempfile::TempDir,
    port: u16,
    pub user: String,
    child: Child,
}

impl Drop for Samba {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn smbd() -> Option<PathBuf> {
    ["/usr/sbin/smbd", "/usr/bin/smbd"]
        .iter()
        .map(PathBuf::from)
        .find(|p| p.is_file())
}

fn serve(conf: &Path, port: u16) -> Child {
    let child = Command::new(smbd().unwrap())
        .args(["--foreground", "--no-process-group", "-p"])
        .arg(port.to_string())
        .arg("-s")
        .arg(conf)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    for _ in 0..100 {
        if std::net::TcpStream::connect(("127.0.0.1", port)).is_ok() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    child
}

impl Samba {
    /// Shares "films", for its user, and "open", for all.
    pub fn start() -> Option<Samba> {
        if smbd().is_none() {
            eprintln!("no Samba here: not tested");
            return None;
        }
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        let user = Command::new("id").arg("-un").output().unwrap().stdout;
        let user = String::from_utf8(user).unwrap().trim().to_string();
        for s in ["state", "films/New/Größe #1", "open"] {
            std::fs::create_dir_all(d.join(s)).unwrap();
        }
        // (A guest is another user, who has to get here.)
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            for p in [d.to_path_buf(), d.join("open")] {
                std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o755)).unwrap();
            }
        }
        let at = d.display();
        let conf = d.join("smb.conf");
        let dirs: String = ["private dir", "lock directory", "state directory"]
            .iter()
            .chain(&["cache directory", "pid directory", "ncalrpc dir"])
            .map(|k| format!("{k} = {at}/state\n"))
            .collect();
        std::fs::write(
            &conf,
            format!(
                "[global]\n{dirs}log file = {at}/state/log\nserver role = standalone\n\
                 map to guest = never\ndisable spoolss = yes\nload printers = no\n\
                 interfaces = 127.0.0.1/8\nbind interfaces only = yes\n\
                 [films]\npath = {at}/films\nread only = yes\n\
                 [open]\npath = {at}/open\nguest ok = yes\n"
            ),
        )
        .unwrap();
        let mut add = Command::new("smbpasswd")
            .arg("-c")
            .arg(&conf)
            .args(["-s", "-a", &user])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        let twice = format!("{PASSWORD}\n{PASSWORD}\n");
        std::io::Write::write_all(&mut add.stdin.take().unwrap(), twice.as_bytes()).unwrap();
        assert!(add.wait().unwrap().success());
        let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = free.local_addr().unwrap().port();
        drop(free);
        let child = serve(&conf, port);
        Some(Samba {
            dir,
            port,
            user,
            child,
        })
    }

    pub fn restart(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        // (Those it made for each connection.)
        let _ = Command::new("pkill")
            .arg("-f")
            .arg(self.dir.path())
            .status();
        self.child = serve(&self.dir.path().join("smb.conf"), self.port);
    }

    pub fn path(&self, p: &str) -> PathBuf {
        PathBuf::from(format!("smb://127.0.0.1:{}{p}", self.port))
    }
    pub fn server(&self) -> String {
        format!("127.0.0.1:{}", self.port)
    }
}
