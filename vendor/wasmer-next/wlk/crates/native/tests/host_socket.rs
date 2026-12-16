#![cfg(target_os = "linux")]
//! Guest AF_UNIX sockets reaching host services on allowlisted paths.

use std::{
    io::{Read, Write},
    os::{
        fd::{AsRawFd, FromRawFd, OwnedFd, RawFd},
        unix::{ffi::OsStrExt, net::UnixListener, process::CommandExt},
    },
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    sync::{OnceLock, mpsc},
    thread,
    time::Duration,
};

const BUILD_TIMEOUT: Duration = Duration::from_secs(45);
const RUN_TIMEOUT: Duration = Duration::from_secs(30);

fn fixtures_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

fn bounded(mut command: Command, timeout: Duration) -> Output {
    command
        .process_group(0)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let child = command.spawn().expect("spawn bounded command");
    let group = child.id() as libc::pid_t;
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || {
        let _ = sender.send(child.wait_with_output());
    });
    match receiver.recv_timeout(timeout) {
        Ok(output) => output.expect("wait for command"),
        Err(_) => {
            // SAFETY: a negative PID addresses the process group started above.
            unsafe { libc::kill(-group, libc::SIGKILL) };
            panic!("command exceeded {timeout:?}: {command:?}");
        }
    }
}

/// The glibc fixtures, built once into a directory of this test binary's own.
fn fixture(name: &str) -> Option<PathBuf> {
    static BUILT: OnceLock<Option<PathBuf>> = OnceLock::new();
    let out = BUILT.get_or_init(|| {
        let compiler = std::env::var_os("DYNAMIC_GLIBC_CC").unwrap_or_else(|| "gcc".into());
        Command::new(&compiler).arg("--version").output().ok()?;
        // Nextest gives each test its own OnceLock. Keep parallel linker
        // invocations off each other's outputs, as in smoke.rs.
        let out = Path::new(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("dynamic-libs-{}", std::process::id()))
            .join("glibc-host-socket");
        let mut build = Command::new("bash");
        build
            .arg(fixtures_dir().join("build-dynamic.sh"))
            .env("DYNAMIC_OUT", &out)
            .env("DYNAMIC_CC", &compiler);
        let output = bounded(build, BUILD_TIMEOUT);
        assert!(
            output.status.success(),
            "dynamic fixture build failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        Some(out)
    });
    Some(out.as_ref()?.join("bin").join(name))
}

/// A short private directory: `sun_path` holds at most 107 bytes.
struct SocketDir(PathBuf);

impl SocketDir {
    fn new(label: &str) -> Self {
        let path = PathBuf::from(format!("/tmp/wlk-{label}-{}", std::process::id()));
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn path(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for SocketDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Echoes each message upper-cased; `late` after a delay, so the guest's read blocks.
fn echo_server(path: &Path) -> thread::JoinHandle<()> {
    let listener = UnixListener::bind(path).unwrap();
    thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut buf = [0u8; 64];
        loop {
            let n = match stream.read(&mut buf) {
                Ok(0) | Err(_) => return,
                Ok(n) => n,
            };
            if &buf[..n] == b"late" {
                thread::sleep(Duration::from_millis(300));
            }
            let reply = buf[..n].to_ascii_uppercase();
            if stream.write_all(&reply).is_err() {
                return;
            }
        }
    })
}

#[test]
fn guest_sockets_reach_allowlisted_host_services_and_poll_with_wlk_files() {
    let Some(program) = fixture("host_socket") else {
        eprintln!("skipping host socket fixture: no gcc found");
        return;
    };
    let dir = SocketDir::new("echo");
    let allowed = dir.path("echo");
    let other = dir.path("other");
    let server = echo_server(&allowed);
    let _other = UnixListener::bind(&other).unwrap();

    let mut command = Command::new(env!("CARGO_BIN_EXE_wlk-native"));
    command
        .arg("--host-socket")
        .arg(&allowed)
        .arg(&program)
        .arg(&allowed)
        .arg(&other);
    let output = bounded(command, RUN_TIMEOUT);
    server.join().unwrap();
    assert!(
        output.status.success(),
        "status {}\n{}\n{}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "not-allowlisted=-1 ECONNREFUSED\n\
         connect=ok\n\
         is-socket=1\n\
         write=4\n\
         read=4 PING\n\
         send=4\n\
         blocking-recv=4 LATE\n\
         epoll-eventfd=1 tag=2\n\
         epoll-socket=1 tag=1\n\
         read-after-epoll=4 POKE\n\
         eof=0\n\
         dup-closed-peer=-1\n"
    );
}

/// `recvmsg` of one byte and at most one descriptor.
fn receive_fd(socket: RawFd) -> (u8, Option<OwnedFd>) {
    let mut byte = 0u8;
    let mut iov = libc::iovec {
        iov_base: (&mut byte as *mut u8).cast(),
        iov_len: 1,
    };
    let mut control = [0u8; 64];
    // SAFETY: zero is a valid msghdr; its pointers outlive the call.
    let mut header: libc::msghdr = unsafe { std::mem::zeroed() };
    header.msg_iov = &mut iov;
    header.msg_iovlen = 1;
    header.msg_control = control.as_mut_ptr().cast();
    header.msg_controllen = control.len();
    assert_eq!(unsafe { libc::recvmsg(socket, &mut header, 0) }, 1);
    // SAFETY: CMSG_FIRSTHDR reads the header just filled in.
    let cmsg = unsafe { libc::CMSG_FIRSTHDR(&header) };
    if cmsg.is_null() {
        return (byte, None);
    }
    // SAFETY: the control message carries one descriptor this process now owns.
    let fd = unsafe { std::ptr::read_unaligned(libc::CMSG_DATA(cmsg).cast::<i32>()) };
    (byte, Some(unsafe { OwnedFd::from_raw_fd(fd) }))
}

fn send_fd(socket: RawFd, byte: u8, fd: RawFd) {
    let mut iov = libc::iovec {
        iov_base: (&byte as *const u8).cast_mut().cast(),
        iov_len: 1,
    };
    let space = unsafe { libc::CMSG_SPACE(4) } as usize;
    let mut control = vec![0u8; space];
    // SAFETY: zero is a valid msghdr; its pointers outlive the call.
    let mut header: libc::msghdr = unsafe { std::mem::zeroed() };
    header.msg_iov = &mut iov;
    header.msg_iovlen = 1;
    header.msg_control = control.as_mut_ptr().cast();
    header.msg_controllen = space;
    // SAFETY: the control buffer has room for one descriptor's message.
    unsafe {
        let cmsg = libc::CMSG_FIRSTHDR(&header);
        (*cmsg).cmsg_level = libc::SOL_SOCKET;
        (*cmsg).cmsg_type = libc::SCM_RIGHTS;
        (*cmsg).cmsg_len = libc::CMSG_LEN(4) as usize;
        std::ptr::write_unaligned(libc::CMSG_DATA(cmsg).cast::<i32>(), fd);
        assert_eq!(libc::sendmsg(socket, &header, 0), 1);
    }
}

/// Map `len` shared bytes of `fd` and return them as text up to the first NUL.
fn shared_text(fd: RawFd, offset: usize) -> String {
    // SAFETY: a shared read-only mapping of a live memfd, unmapped before returning.
    unsafe {
        let base = libc::mmap(
            std::ptr::null_mut(),
            4096,
            libc::PROT_READ,
            libc::MAP_SHARED,
            fd,
            0,
        );
        assert_ne!(base, libc::MAP_FAILED);
        let bytes = std::slice::from_raw_parts(base.cast::<u8>().add(offset), 4096 - offset);
        let end = bytes
            .iter()
            .position(|byte| *byte == 0)
            .unwrap_or(bytes.len());
        let text = String::from_utf8_lossy(&bytes[..end]).into_owned();
        libc::munmap(base, 4096);
        text
    }
}

#[test]
fn memfds_cross_host_sockets_in_both_directions() {
    let Some(program) = fixture("host_rights") else {
        eprintln!("skipping host rights fixture: no gcc found");
        return;
    };
    let dir = SocketDir::new("rights");
    let path = dir.path("rights");
    let listener = UnixListener::bind(&path).unwrap();
    let server = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let socket = stream.as_raw_fd();
        let (byte, guest_pool) = receive_fd(socket);
        let guest_pool = guest_pool.expect("the guest sent its memfd");
        let from_guest = shared_text(guest_pool.as_raw_fd(), 0);
        let (_, clipboard) = receive_fd(socket);
        let mut clipboard = std::fs::File::from(clipboard.expect("the guest sent a pipe"));
        clipboard.write_all(b"clip text").unwrap();
        drop(clipboard);

        // SAFETY: a fresh memfd this test owns, filled and sent to the guest.
        let keymap = unsafe {
            let fd = libc::memfd_create(c"host-keymap".as_ptr(), libc::MFD_CLOEXEC);
            assert!(fd >= 0);
            assert_eq!(libc::ftruncate(fd, 4096), 0);
            assert_eq!(libc::pwrite(fd, c"from host".as_ptr().cast(), 9, 0), 9);
            OwnedFd::from_raw_fd(fd)
        };
        send_fd(socket, b'k', keymap.as_raw_fd());
        // The same memfd again, opened read-only.
        let path = format!("/proc/self/fd/{}", keymap.as_raw_fd());
        let readonly = std::fs::File::open(path).unwrap();
        send_fd(socket, b'r', readonly.as_raw_fd());
        let mut fds = [0; 2];
        // SAFETY: pipe writes two new descriptors into the array.
        assert_eq!(unsafe { libc::pipe(fds.as_mut_ptr()) }, 0);
        let (read_end, write_end) =
            unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) };
        send_fd(socket, b'p', read_end.as_raw_fd());
        drop(read_end);
        thread::sleep(Duration::from_millis(300));
        let mut write_end = std::fs::File::from(write_end);
        write_end.write_all(b"late").unwrap();
        let mut done = [0u8; 1];
        stream.read_exact(&mut done).unwrap();
        let guest_wrote = shared_text(keymap.as_raw_fd(), 64);
        stream.write_all(b"a").unwrap();
        (byte, from_guest, guest_wrote)
    });

    let mut command = Command::new(env!("CARGO_BIN_EXE_wlk-native"));
    command
        .arg("--host-socket")
        .arg(&path)
        .arg(&program)
        .arg(&path);
    let output = bounded(command, RUN_TIMEOUT);
    let (byte, from_guest, guest_wrote) = server.join().unwrap();
    assert!(
        output.status.success(),
        "status {}\n{}\n{}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!((byte, from_guest.as_str()), (b'm', "from guest"));
    assert_eq!(guest_wrote, "guest wrote");
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "sendmsg=1\n\
         send-wlk-eventfd=-1 EOPNOTSUPP\n\
         send-pipe=1\n\
         clipboard=9 clip text\n\
         recvmsg=1 byte=k fd=ok cloexec=1\n\
         host-memfd=from host\n\
         readonly-shared-read=from host\n\
         readonly-shared-write=EACCES\n\
         readonly-private-write=ok\n\
         readonly-write=-1 EBADF\n\
         host-pipe-read=4 late\n\
         done=1\n\
         ack=1\n"
    );
}

#[test]
fn sendmmsg_and_recvmmsg_batch_messages_on_host_sockets() {
    let Some(program) = fixture("host_mmsg") else {
        eprintln!("skipping host mmsg fixture: no gcc found");
        return;
    };
    let dir = SocketDir::new("mmsg");
    let path = dir.path("seqpacket");
    // SAFETY: a new socket bound to a fresh path, owned below.
    let listener = unsafe {
        let fd = libc::socket(libc::AF_UNIX, libc::SOCK_SEQPACKET | libc::SOCK_CLOEXEC, 0);
        assert!(fd >= 0);
        let mut address: libc::sockaddr_un = std::mem::zeroed();
        address.sun_family = libc::AF_UNIX as libc::sa_family_t;
        for (slot, byte) in address.sun_path.iter_mut().zip(path.as_os_str().as_bytes()) {
            *slot = *byte as libc::c_char;
        }
        let len = std::mem::size_of::<libc::sockaddr_un>() as libc::socklen_t;
        assert_eq!(
            libc::bind(fd, (&address as *const libc::sockaddr_un).cast(), len),
            0
        );
        assert_eq!(libc::listen(fd, 1), 0);
        OwnedFd::from_raw_fd(fd)
    };
    let server = thread::spawn(move || {
        // SAFETY: accept on the listening socket; the connection is owned below.
        let peer = unsafe {
            let fd = libc::accept(
                listener.as_raw_fd(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            );
            assert!(fd >= 0);
            OwnedFd::from_raw_fd(fd)
        };
        let mut seen = Vec::new();
        for _ in 0..2 {
            let mut message = [0u8; 16];
            // SAFETY: a writable buffer of its own length on a live socket.
            let len = unsafe { libc::recv(peer.as_raw_fd(), message.as_mut_ptr().cast(), 16, 0) };
            assert!(len > 0);
            let answer = message[..len as usize].to_ascii_uppercase();
            seen.push(String::from_utf8_lossy(&message[..len as usize]).into_owned());
            // SAFETY: a readable buffer of its own length on a live socket.
            assert_eq!(
                unsafe { libc::send(peer.as_raw_fd(), answer.as_ptr().cast(), answer.len(), 0) },
                len
            );
        }
        let mut rest = [0u8; 1];
        // SAFETY: waits for the guest to close its end.
        unsafe { libc::recv(peer.as_raw_fd(), rest.as_mut_ptr().cast(), 1, 0) };
        seen
    });

    let mut command = Command::new(env!("CARGO_BIN_EXE_wlk-native"));
    command
        .arg("--host-socket")
        .arg(&path)
        .arg(&program)
        .arg(&path);
    let output = bounded(command, RUN_TIMEOUT);
    let seen = server.join().unwrap();
    assert!(
        output.status.success(),
        "status {}\n{}\n{}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(seen, ["one", "three"], "one message per entry");
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "sendmmsg=2 len=3,5\n\
         recvmmsg-timeout=1 ONE/3 left=0\n\
         recvmmsg=1 THREE/5\n\
         recvmmsg-empty=-1 EAGAIN\n"
    );
}

#[test]
fn a_chrooted_guest_does_not_reach_host_sockets_by_its_old_paths() {
    let Some(program) = fixture("host_chroot") else {
        eprintln!("skipping host chroot fixture: no gcc found");
        return;
    };
    let dir = SocketDir::new("chroot");
    let echo = dir.path("echo");
    let jail = dir.path("jail");
    std::fs::create_dir_all(&jail).unwrap();
    let _echo = UnixListener::bind(&echo).unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_wlk-native"));
    command
        .arg("--host-socket")
        .arg(&echo)
        .arg(&program)
        .arg(&jail)
        .arg(&echo);
    let output = bounded(command, RUN_TIMEOUT);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "chrooted-connect=ENOENT\n"
    );
}

#[test]
fn relative_socket_paths_resolve_against_the_guest_working_directory() {
    let Some(program) = fixture("host_connect") else {
        eprintln!("skipping host connect fixture: no gcc found");
        return;
    };
    let dir = SocketDir::new("relative");
    let allowed = dir.path("allowed");
    let secret = dir.path("secret");
    std::fs::create_dir_all(&allowed).unwrap();
    std::fs::create_dir_all(&secret).unwrap();
    let _echo = UnixListener::bind(allowed.join("echo")).unwrap();
    let _secret = UnixListener::bind(secret.join("sock")).unwrap();

    let mut pattern = allowed.clone().into_os_string();
    pattern.push("/*");
    let mut command = Command::new(env!("CARGO_BIN_EXE_wlk-native"));
    command
        .current_dir(&allowed)
        .arg("--host-socket")
        .arg(&pattern)
        .arg(&program)
        .arg("../secret/sock")
        .arg("../secret/sock")
        .arg("echo");
    let output = bounded(command, RUN_TIMEOUT);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    let connects: Vec<&str> = stdout
        .lines()
        .filter(|line| line.starts_with("connect-"))
        .collect();
    assert_eq!(
        connects,
        ["connect-0=ECONNREFUSED", "connect-1=ok"],
        "{stdout}"
    );
}

#[test]
fn the_allowlist_judges_where_a_socket_path_really_leads() {
    let Some(program) = fixture("host_connect") else {
        eprintln!("skipping host connect fixture: no gcc found");
        return;
    };
    let dir = SocketDir::new("allow");
    let allowed = dir.path("allowed");
    let secret = dir.path("secret");
    std::fs::create_dir_all(allowed.join("sub")).unwrap();
    std::fs::create_dir_all(&secret).unwrap();
    let _echo = UnixListener::bind(allowed.join("echo")).unwrap();
    let _secret = UnixListener::bind(secret.join("sock")).unwrap();
    let _nested = UnixListener::bind(allowed.join("sub/sock")).unwrap();
    std::os::unix::fs::symlink(secret.join("sock"), allowed.join("link")).unwrap();

    let mut pattern = allowed.clone().into_os_string();
    pattern.push("/*");
    let mut command = Command::new(env!("CARGO_BIN_EXE_wlk-native"));
    command
        .arg("--host-socket")
        .arg(&pattern)
        .arg(&program)
        .arg(secret.join("sock"))
        .arg(allowed.join("link"))
        .arg(format!("{}/../secret/sock", allowed.display()))
        .arg(allowed.join("sub/sock"))
        .arg(secret.join("sock"))
        .arg(allowed.join("echo"));
    let output = bounded(command, RUN_TIMEOUT);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    let connects: Vec<&str> = stdout
        .lines()
        .filter(|line| line.starts_with("connect-"))
        .collect();
    assert_eq!(
        connects,
        [
            "connect-0=ECONNREFUSED", // a symlink out of the allowed directory
            "connect-1=ECONNREFUSED", // `..` out of it
            "connect-2=ECONNREFUSED", // `*` does not reach into subdirectories
            "connect-3=ECONNREFUSED", // not allowlisted
            "connect-4=ok",
        ],
        "{stdout}"
    );
    // The connected host socket takes no other destination from the guest.
    let checks: Vec<&str> = stdout
        .lines()
        .filter(|line| !line.starts_with("connect-"))
        .collect();
    assert_eq!(
        checks,
        [
            "reconnect=-1 EISCONN",
            "sendto-address=-1 EISCONN",
            "sendmsg-name=-1 EISCONN",
        ]
    );
}

#[test]
fn a_full_host_backlog_fails_a_nonblocking_connect_without_stalling() {
    let Some(program) = fixture("host_backlog") else {
        eprintln!("skipping host backlog fixture: no gcc found");
        return;
    };
    let dir = SocketDir::new("backlog");
    let path = dir.path("full");
    let listener = UnixListener::bind(&path).unwrap();
    // SAFETY: shrinking the backlog of a listener this test owns.
    assert_eq!(unsafe { libc::listen(listener.as_raw_fd(), 0) }, 0);
    let mut command = Command::new(env!("CARGO_BIN_EXE_wlk-native"));
    command
        .arg("--host-socket")
        .arg(&path)
        .arg(&program)
        .arg(&path);
    let output = bounded(command, RUN_TIMEOUT);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "backlog-full=EAGAIN connected=some\n\
         blocking-connect=-1 EINTR waited=until-signal\n"
    );
}
