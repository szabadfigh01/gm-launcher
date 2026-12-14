//! Feladatsor futtatása háttérszálon, élő naplóval.

use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

pub const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const CREATE_NEW_CONSOLE: u32 = 0x0000_0010;

#[derive(Clone)]
pub enum JobKind {
    Script { path: PathBuf, args: Vec<String>, own_window: bool },
    App { winget: Option<String>, choco: Option<String> },
}

#[derive(Clone)]
pub struct Job {
    pub title: String,
    pub kind: JobKind,
}

pub enum Event {
    Line(String),
    Started(usize),
    Failed,
    Finished,
}

pub struct Run {
    pub events: Receiver<Event>,
    pub titles: Vec<String>,
    pub current: usize,
    pub failed: usize,
    pub done: bool,
    cancel: Arc<AtomicBool>,
    pid: Arc<AtomicU32>,
}

impl Run {
    /// A saját magunk által indított folyamatfát állítja le, és a sor többi elemét eldobja.
    pub fn stop(&self) {
        self.cancel.store(true, Ordering::SeqCst);
        let pid = self.pid.load(Ordering::SeqCst);
        if pid != 0 {
            let _ = Command::new("taskkill")
                .args(["/T", "/F", "/PID", &pid.to_string()])
                .creation_flags(CREATE_NO_WINDOW)
                .status();
        }
    }
}

pub fn data_dir() -> PathBuf {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("GeomegaLauncher")
}

fn quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

/// A kapcsolókat (`-Silent`) csupaszon, minden mást idézőjelben adjuk át.
fn ps_arg(a: &str) -> String {
    let is_switch = a
        .strip_prefix('-')
        .is_some_and(|r| !r.is_empty() && r.chars().all(|c| c.is_ascii_alphanumeric()));
    if is_switch { a.to_string() } else { quote(a) }
}

fn command_text(kind: &JobKind) -> String {
    let body = match kind {
        JobKind::Script { path, args, .. } => {
            let args: Vec<String> = args.iter().map(|a| ps_arg(a)).collect();
            format!(
                "$global:LASTEXITCODE = 0; & {} {}; if (-not $?) {{ if ($LASTEXITCODE) {{ exit $LASTEXITCODE }} else {{ exit 1 }} }}",
                quote(&path.to_string_lossy()),
                args.join(" ")
            )
        }
        JobKind::App { winget, choco } => {
            let w = quote(winget.as_deref().unwrap_or(""));
            let c = quote(choco.as_deref().unwrap_or(""));
            format!(
                "$w = {w}; $c = {c}; \
                 if ($w -and (Get-Command winget -ErrorAction SilentlyContinue)) {{ \
                   winget install --id $w --exact --source winget --silent --accept-package-agreements --accept-source-agreements --disable-interactivity; \
                   if ($LASTEXITCODE -in 0, -1978335189, -1978335135) {{ exit 0 }}; exit $LASTEXITCODE \
                 }} elseif ($c -and (Get-Command choco -ErrorAction SilentlyContinue)) {{ \
                   choco install $c -y --no-progress; exit $LASTEXITCODE \
                 }} else {{ throw 'Sem winget, sem Chocolatey nem érhető el ehhez a csomaghoz.' }}"
            )
        }
    };
    format!(
        "[Console]::OutputEncoding = [Text.Encoding]::UTF8; $ProgressPreference = 'SilentlyContinue'; try {{ {body}; exit 0 }} catch {{ Write-Output \"HIBA: $_\"; exit 1 }}"
    )
}

fn pipe_lines(stream: impl Read + Send + 'static, tx: Sender<Event>, closed: Sender<()>) {
    thread::spawn(move || {
        for chunk in BufReader::new(stream).split(b'\n') {
            let Ok(bytes) = chunk else { break };
            let line = String::from_utf8_lossy(&bytes).trim_end().to_string();
            if !line.is_empty() && tx.send(Event::Line(line)).is_err() {
                break;
            }
        }
        let _ = closed.send(());
    });
}

fn run_job(job: &Job, root: &Path, tx: &Sender<Event>, pid: &AtomicU32) -> Result<(), String> {
    let mut cmd = Command::new("powershell.exe");
    cmd.args(["-NoProfile", "-ExecutionPolicy", "Bypass"]);
    let own_window = matches!(job.kind, JobKind::Script { own_window: true, .. });
    if !own_window {
        cmd.arg("-NonInteractive");
    }
    cmd.arg("-Command").arg(command_text(&job.kind));
    // Ugyanazok a környezeti változók, mint a régi telepítőben, hogy a meglévő scriptek működjenek.
    cmd.env("GEOMEGA_ROOT", root)
        .env("GEOMEGA_SOFTWARE_ROOT", root.join("Software"))
        .env("GEOMEGA_SCRIPTS_ROOT", root.join("PowerShell_Scripts"))
        .env("GEOMEGA_WRITABLE_ROOT", data_dir());
    if let JobKind::Script { path, .. } = &job.kind {
        if let Some(dir) = path.parent() {
            cmd.current_dir(dir);
        }
    }
    if own_window {
        cmd.creation_flags(CREATE_NEW_CONSOLE);
    } else {
        cmd.creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
    }

    let mut child = cmd.spawn().map_err(|e| format!("Nem indítható a PowerShell: {e}"))?;
    pid.store(child.id(), Ordering::SeqCst);
    let (closed_tx, closed_rx) = channel();
    let mut streams = 0;
    if let Some(out) = child.stdout.take() {
        pipe_lines(out, tx.clone(), closed_tx.clone());
        streams += 1;
    }
    if let Some(err) = child.stderr.take() {
        pipe_lines(err, tx.clone(), closed_tx.clone());
        streams += 1;
    }
    let status = child.wait();
    pid.store(0, Ordering::SeqCst);
    // Egy háttérben maradt gyerekfolyamat nyitva tarthatja a csöveket, ezért nem várunk rájuk örökké.
    for _ in 0..streams {
        let _ = closed_rx.recv_timeout(Duration::from_secs(2));
    }
    match status {
        Ok(s) if s.success() => Ok(()),
        Ok(s) => Err(format!("kilépési kód: {}", s.code().unwrap_or(-1))),
        Err(e) => Err(e.to_string()),
    }
}

pub fn start(jobs: Vec<Job>, root: PathBuf, dry_run: bool, repaint: impl Fn() + Send + 'static) -> Run {
    let (tx, events) = channel();
    let (ui_tx, inner_rx) = channel::<Event>();
    let cancel = Arc::new(AtomicBool::new(false));
    let pid = Arc::new(AtomicU32::new(0));
    let titles = jobs.iter().map(|j| j.title.clone()).collect();

    // Naplózó szál: fájlba ír, majd továbbadja a felületnek.
    thread::spawn(move || {
        let dir = data_dir().join("logs");
        let _ = fs::create_dir_all(&dir);
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let mut file = fs::File::create(dir.join(format!("run-{stamp}.log"))).ok();
        let start = Instant::now();
        for event in inner_rx {
            let event = match event {
                Event::Line(l) => {
                    let s = start.elapsed().as_secs();
                    let l = format!("{:02}:{:02}  {l}", s / 60, s % 60);
                    if let Some(f) = file.as_mut() {
                        let _ = writeln!(f, "{l}");
                    }
                    Event::Line(l)
                }
                other => other,
            };
            if tx.send(event).is_err() {
                break;
            }
            repaint();
        }
    });

    let (cancel2, pid2) = (cancel.clone(), pid.clone());
    thread::spawn(move || {
        let total = jobs.len();
        for (i, job) in jobs.iter().enumerate() {
            if cancel2.load(Ordering::SeqCst) {
                let _ = ui_tx.send(Event::Line("Leállítva.".into()));
                break;
            }
            let _ = ui_tx.send(Event::Started(i));
            let _ = ui_tx.send(Event::Line(format!("[{}/{total}] {}", i + 1, job.title)));
            let result = if dry_run {
                let _ = ui_tx.send(Event::Line(format!("  PRÓBAÜZEM, ez futna: {}", command_text(&job.kind))));
                Ok(())
            } else {
                run_job(job, &root, &ui_tx, &pid2)
            };
            match result {
                Ok(()) => {
                    let _ = ui_tx.send(Event::Line(format!("  OK  {}", job.title)));
                }
                Err(e) => {
                    let _ = ui_tx.send(Event::Failed);
                    let _ = ui_tx.send(Event::Line(format!("  HIBA  {}: {e}", job.title)));
                }
            }
        }
        let _ = ui_tx.send(Event::Finished);
    });

    Run { events, titles, current: 0, failed: 0, done: false, cancel, pid }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Valódi PowerShellt indít egy ártalmatlan ideiglenes scripttel.
    #[test]
    fn runs_scripts_and_reports_exit_codes() {
        let dir = std::env::temp_dir().join(format!("gm teszt ' {}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let write = |name: &str, body: &str| {
            let path = dir.join(name);
            fs::write(&path, format!("\u{feff}{body}")).unwrap();
            path
        };
        let ok = write(
            "ok.ps1",
            "param([string]$Ids, [switch]$Silent)\nWrite-Output \"árvíztűrő ids=$Ids silent=$Silent\"\nWrite-Output \"root=$env:GEOMEGA_ROOT\"\ncmd /c exit 5\nWrite-Output 'vége'",
        );
        let exit = write("exit.ps1", "exit 3");
        let throw = write("throw.ps1", "$ErrorActionPreference = 'Stop'\nthrow 'elszállt'");
        let job = |path: PathBuf, args: &[&str]| Job {
            title: path.file_name().unwrap().to_string_lossy().into_owned(),
            kind: JobKind::Script {
                path,
                args: args.iter().map(|a| a.to_string()).collect(),
                own_window: false,
            },
        };

        let run = start(
            vec![job(ok, &["-Ids", "a,b", "-Silent"]), job(exit, &[]), job(throw, &[])],
            dir.clone(),
            false,
            || {},
        );
        let (mut log, mut failed) = (Vec::new(), 0);
        loop {
            match run.events.recv_timeout(Duration::from_secs(60)).expect("időtúllépés") {
                Event::Line(l) => log.push(l),
                Event::Failed => failed += 1,
                Event::Finished => break,
                Event::Started(_) => {}
            }
        }
        let log = log.join("\n");
        let _ = fs::remove_dir_all(&dir);

        assert!(log.contains("árvíztűrő ids=a,b silent=True"), "{log}");
        assert!(log.contains(&format!("root={}", dir.display())), "{log}");
        assert!(log.contains("OK  ok.ps1"), "{log}");
        assert!(log.contains("HIBA  exit.ps1"), "{log}");
        assert!(log.contains("elszállt"), "{log}");
        assert_eq!(failed, 2, "{log}");
    }

    #[test]
    fn switches_stay_bare_and_values_are_quoted() {
        assert_eq!(ps_arg("-Silent"), "-Silent");
        assert_eq!(ps_arg("a,b"), "'a,b'");
        assert_eq!(ps_arg("it's"), "'it''s'");
        assert_eq!(ps_arg("-x; calc"), "'-x; calc'");
    }
}
