//! Video frames, through ffmpeg when it is installed.

use std::{
    ffi::{OsStr, OsString},
    io::{self, Read},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::mpsc,
    time::{Duration, Instant},
};

use crate::fingerprint::{Cancel, Fingerprint, FingerprintError, Picture, Plane};

/// An ffmpeg on this machine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ffmpeg {
    pub ffmpeg: PathBuf,
}

/// The longest one run of ffmpeg may take: seeking in a long video on a slow
/// disk takes seconds, a damaged file can take forever.
const LIMIT: Duration = Duration::from_secs(30);

/// Where the five frames are, as parts of the length. Not the very ends, which
/// are often black.
const PLACES: [f64; 5] = [0.08, 0.3, 0.5, 0.7, 0.92];

/// Frames read at each place. A copy at another frame rate, or cut from another
/// container, can be a frame or two off.
const RUN: usize = 5;

/// The long side frames are compared at.
const FRAME_SIDE: u32 = 512;

/// Loudness samples a second, and seconds listened to at each place.
const LOUDNESS_RATE: usize = 40;
const LISTEN_SECONDS: f64 = 2.0;
const AUDIO_RATE: usize = 8000;

/// What two videos are compared by.
pub(crate) struct Clip {
    /// At each of [`PLACES`], a few frames in a row; empty where there were none.
    pub(crate) places: Vec<Vec<Picture>>,
    /// At each of [`PLACES`], how loud it is over time in decibels. `None` without sound.
    pub(crate) sound: Option<Vec<Vec<f32>>>,
}

impl Clip {
    /// Roughly the memory it takes.
    pub(crate) fn bytes(&self) -> usize {
        self.places.iter().flatten().map(Picture::bytes).sum()
    }
}

struct Output {
    stdout: Vec<u8>,
    stderr: Vec<u8>,
    ok: bool,
}

impl Ffmpeg {
    /// Looks next to dupe's own executable, then on the `PATH`. On Windows it
    /// must never flash a console window (`CREATE_NO_WINDOW` on every spawn).
    pub fn find() -> Option<Self> {
        let name = if cfg!(windows) {
            "ffmpeg.exe"
        } else {
            "ffmpeg"
        };
        let beside = std::env::current_exe()
            .ok()
            .and_then(|exe| exe.parent().map(Path::to_path_buf));
        let path = std::env::var_os("PATH").unwrap_or_default();
        beside
            .into_iter()
            .chain(std::env::split_paths(&path))
            // An empty or relative entry means "the current folder", which could be the
            // very folder being scanned.
            .filter(|folder| folder.is_absolute())
            .map(|folder| Self {
                ffmpeg: folder.join(name),
            })
            .find(|found| found.ffmpeg.is_file() && found.runs())
    }

    fn runs(&self) -> bool {
        self.run(
            [OsStr::new("-version")],
            Duration::from_secs(10),
            &Cancel::default(),
        )
        .is_ok_and(|out| out.ok && out.stdout.starts_with(b"ffmpeg"))
    }

    /// The fingerprints of five frames spread over the video.
    pub fn frames(
        &self,
        path: &Path,
        duration_ms: u64,
    ) -> Result<Vec<Fingerprint>, FingerprintError> {
        let clip = self.clip(path, duration_ms, &Cancel::default())?;
        let middle = |run: &Vec<Picture>| run.get(run.len() / 2).map(Fingerprint::of);
        Ok(clip.places.iter().filter_map(middle).collect())
    }

    /// The frames and sound two videos are compared by. `length_ms` must be the
    /// same for both, so that both are read at the same moments.
    pub(crate) fn clip(
        &self,
        path: &Path,
        length_ms: u64,
        cancel: &Cancel,
    ) -> Result<Clip, FingerprintError> {
        let mut places = Vec::with_capacity(PLACES.len());
        let mut listen = false;
        for place in PLACES {
            let at = length_ms as f64 / 1000.0 * place;
            let out = self
                .run(
                    arguments(
                        Some(at),
                        path,
                        &[
                            "-map",
                            "0:V:0",
                            "-frames:v",
                            &RUN.to_string(),
                            "-vf",
                            &format!(
                                "scale=w='max(2,trunc({FRAME_SIDE}*min(1,iw*sar/ih)/2)*2)'\
                                 :h='max(2,trunc({FRAME_SIDE}*min(1,ih/(iw*sar))/2)*2)'\
                                 :flags=area:out_range=tv,format=yuv420p"
                            ),
                            "-f",
                            "yuv4mpegpipe",
                        ],
                    ),
                    LIMIT,
                    cancel,
                )
                .map_err(|e| FingerprintError::Unreadable(e.to_string()))?;
            listen |= String::from_utf8_lossy(&out.stderr)
                .lines()
                .take_while(|line| !line.starts_with("Output"))
                .any(|line| line.contains("Stream #") && line.contains("Audio:"));
            places.push(y4m(&out.stdout));
        }
        if places.iter().all(Vec::is_empty) {
            return Err(FingerprintError::Unreadable("no frames".into()));
        }
        let sound = listen
            .then(|| {
                PLACES
                    .iter()
                    .map(|place| self.loudness(path, length_ms as f64 / 1000.0 * place, cancel))
                    .collect::<Result<_, _>>()
            })
            .transpose()?;
        Ok(Clip { places, sound })
    }

    fn loudness(
        &self,
        path: &Path,
        at: f64,
        cancel: &Cancel,
    ) -> Result<Vec<f32>, FingerprintError> {
        let out = self
            .run(
                arguments(
                    Some(at),
                    path,
                    &[
                        "-map",
                        "0:a:0",
                        "-t",
                        &LISTEN_SECONDS.to_string(),
                        "-ac",
                        "1",
                        "-ar",
                        &AUDIO_RATE.to_string(),
                        "-f",
                        "s16le",
                    ],
                ),
                LIMIT,
                cancel,
            )
            .map_err(|e| FingerprintError::Unreadable(e.to_string()))?;
        let samples: Vec<f32> = out
            .stdout
            .as_chunks::<2>()
            .0
            .iter()
            .map(|s| f32::from(i16::from_le_bytes(*s)) / 32768.0)
            .collect();
        Ok(samples
            .as_chunks::<{ AUDIO_RATE / LOUDNESS_RATE }>()
            .0
            .iter()
            .map(|part| {
                let power = part.iter().map(|s| s * s).sum::<f32>() / part.len() as f32;
                // Nothing quieter than -60 dB is heard, or survives a re-save.
                10.0 * power.max(1e-6).log10()
            })
            .collect())
    }

    /// The length of a video whose headers do not tell it: as ffmpeg reads it from the
    /// container, or else from its last packet.
    pub(crate) fn duration_ms(&self, path: &Path, cancel: &Cancel) -> Option<u64> {
        let copy = ["-map", "0:V:0", "-c", "copy", "-progress", "pipe:1", "-f"];
        let output = [&copy[..], &["null"]].concat();
        // Stops at once when the container knew it.
        let out = self.run(arguments(None, path, &[]), LIMIT, cancel).ok()?;
        let text = String::from_utf8_lossy(&out.stderr).into_owned();
        let told = text.split_once("Duration: ").and_then(|(_, rest)| {
            let mut parts = rest.split([',', '\n']).next()?.trim().split(':');
            let mut next = || parts.next()?.parse::<f64>().ok();
            Some(((next()? * 60.0 + next()?) * 60.0 + next()?) * 1000.0)
        });
        let ms = told.filter(|&ms| ms > 0.0).or_else(|| {
            let out = self
                .run(arguments(None, path, &output), LIMIT, cancel)
                .ok()?;
            let text = String::from_utf8_lossy(&out.stdout).into_owned();
            let mut lines = text.lines().rev();
            let last = lines.find_map(|line| line.strip_prefix("out_time_us="))?;
            Some(last.trim().parse::<f64>().ok()? / 1000.0)
        })?;
        (ms > 0.0).then_some(ms.round() as u64)
    }

    /// Writes one frame as a JPEG at most `max_side` wide or tall.
    pub fn still(&self, path: &Path, at_ms: u64, max_side: u32, to: &Path) -> io::Result<()> {
        let out = self.run(
            arguments(
                Some(at_ms as f64 / 1000.0),
                path,
                &[
                    "-map",
                    "0:V:0",
                    "-frames:v",
                    "1",
                    "-vf",
                    &format!(
                        "scale=iw*sar:ih,setsar=1,scale=w='min({max_side},iw)'\
                         :h='min({max_side},ih)':force_original_aspect_ratio=decrease"
                    ),
                    "-c:v",
                    "mjpeg",
                    "-q:v",
                    "2",
                    "-f",
                    "image2pipe",
                ],
            ),
            LIMIT,
            &Cancel::default(),
        )?;
        if !out.stdout.starts_with(&[0xFF, 0xD8]) {
            return Err(io::Error::other("ffmpeg made no picture"));
        }
        std::fs::write(to, out.stdout)
    }

    /// Runs ffmpeg to its end, or kills it at `limit` or on cancel.
    fn run(
        &self,
        args: impl IntoIterator<Item = impl AsRef<OsStr>>,
        limit: Duration,
        cancel: &Cancel,
    ) -> io::Result<Output> {
        let mut command = Command::new(&self.ffmpeg);
        command
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            command.creation_flags(CREATE_NO_WINDOW);
        }
        let mut child = KillOnDrop(command.spawn()?);
        let stdout = collect(child.0.stdout.take());
        let stderr = collect(child.0.stderr.take());
        let started = Instant::now();
        // The readers are never joined: when ffmpeg is a launcher (Chocolatey, Scoop),
        // killing it can leave the real one holding the pipes a little longer.
        let wait = |from: &mpsc::Receiver<Vec<u8>>| loop {
            match from.recv_timeout(Duration::from_millis(25)) {
                Ok(bytes) => return Ok(bytes),
                Err(mpsc::RecvTimeoutError::Disconnected) => return Ok(Vec::new()),
                Err(mpsc::RecvTimeoutError::Timeout) if cancel.is_set() => {
                    return Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"));
                }
                Err(mpsc::RecvTimeoutError::Timeout) if started.elapsed() > limit => {
                    return Err(io::Error::new(
                        io::ErrorKind::TimedOut,
                        "ffmpeg took too long",
                    ));
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
        };
        let stdout = wait(&stdout)?;
        let stderr = wait(&stderr)?;
        loop {
            if let Some(status) = child.0.try_wait()? {
                return Ok(Output {
                    stdout,
                    stderr,
                    ok: status.success(),
                });
            }
            if started.elapsed() > limit || cancel.is_set() {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "ffmpeg took too long",
                ));
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

struct KillOnDrop(Child);

impl Drop for KillOnDrop {
    fn drop(&mut self) {
        if !matches!(self.0.try_wait(), Ok(Some(_))) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}

/// The most one run may print: five frames, or a picture as large as a screen can show.
const MOST_OUTPUT: u64 = 256 << 20;

fn collect(from: Option<impl Read + Send + 'static>) -> mpsc::Receiver<Vec<u8>> {
    let (send, receive) = mpsc::channel();
    if let Some(from) = from {
        std::thread::spawn(move || {
            let mut bytes = Vec::new();
            let _ = from.take(MOST_OUTPUT).read_to_end(&mut bytes);
            let _ = send.send(bytes);
        });
    }
    receive
}

fn arguments(at: Option<f64>, path: &Path, output: &[&str]) -> Vec<OsString> {
    let mut args: Vec<OsString> = [
        "-hide_banner",
        "-nostdin",
        "-nostats",
        // A video file can name others, on the network too. Only ever read this one.
        "-protocol_whitelist",
        "file",
        "-threads",
        "2",
        // A small file can say that it is huge, and ffmpeg would make room for all of it.
        "-max_pixels",
        "100000000",
    ]
    .into_iter()
    .map(Into::into)
    .collect();
    if let Some(at) = at {
        args.extend(["-ss".into(), format!("{at:.3}").into()]);
    }
    let mut input = OsString::from("file:");
    input.push(path);
    args.extend(["-i".into(), input]);
    if !output.is_empty() {
        args.extend(output.iter().map(Into::into));
        args.push("pipe:1".into());
    }
    args
}

/// The frames of a YUV4MPEG2 stream in 4:2:0.
fn y4m(bytes: &[u8]) -> Vec<Picture> {
    let read = || -> Option<Vec<Picture>> {
        let end = bytes.iter().position(|&b| b == b'\n')?;
        let header = std::str::from_utf8(&bytes[..end]).ok()?;
        let mut fields = header.split(' ');
        if fields.next()? != "YUV4MPEG2" {
            return None;
        }
        let field = |name: char| -> Option<usize> {
            let value = header.split(' ').find_map(|f| f.strip_prefix(name))?;
            value.parse().ok().filter(|v| (2..=8192).contains(v))
        };
        let (width, height) = (field('W')?, field('H')?);
        let (half_w, half_h) = (width.div_ceil(2), height.div_ceil(2));
        let (luma, half) = (width * height, half_w * half_h);
        let mut frames = Vec::new();
        let mut rest = &bytes[end + 1..];
        while rest.starts_with(b"FRAME") {
            let start = rest.iter().position(|&b| b == b'\n')? + 1;
            let Some(data) = rest.get(start..start + luma + 2 * half) else {
                break;
            };
            let plane = |data: &[u8], width, height| Plane {
                width,
                height,
                data: data.to_vec(),
            };
            frames.push(Picture {
                size: (width as u32, height as u32),
                file_size: 0,
                luma: plane(&data[..luma], width, height),
                colour: [
                    plane(&data[luma..luma + half], half_w, half_h),
                    plane(&data[luma + half..], half_w, half_h),
                ],
            });
            rest = &rest[start + data.len()..];
        }
        Some(frames)
    };
    read().unwrap_or_default()
}

/// The looks of every frame of a clip, by place.
pub(crate) fn fingerprints(clip: &Clip) -> Vec<Vec<Fingerprint>> {
    let looks = |run: &Vec<Picture>| run.iter().map(Fingerprint::of).collect();
    clip.places.iter().map(looks).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn program(script: &str) -> Option<(tempfile::TempDir, Ffmpeg)> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let folder = tempfile::tempdir().ok()?;
            let ffmpeg = folder.path().join("ffmpeg");
            std::fs::write(&ffmpeg, script).ok()?;
            std::fs::set_permissions(&ffmpeg, std::fs::Permissions::from_mode(0o755)).ok()?;
            Some((folder, Ffmpeg { ffmpeg }))
        }
        #[cfg(not(unix))]
        {
            let _ = script;
            None
        }
    }

    #[test]
    fn a_hung_ffmpeg_is_killed() {
        let Some((_folder, ffmpeg)) = program("#!/bin/sh\necho started\nexec sleep 60\n") else {
            return;
        };
        let started = Instant::now();
        let limit = Duration::from_millis(300);
        let out = ffmpeg.run(["-i"], limit, &Cancel::default());
        assert_eq!(out.err().map(|e| e.kind()), Some(io::ErrorKind::TimedOut));

        let progress = crate::session::Progress::new();
        let cancel = Cancel::of(&progress);
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(200));
            progress.cancel();
        });
        let clip = ffmpeg.clip(Path::new("a.mp4"), 1000, &cancel);
        assert!(clip.is_err());
        assert!(started.elapsed() < Duration::from_secs(10));
    }

    /// More than a pipe holds, on both pipes: reading one after the other would hang.
    #[test]
    fn a_talkative_ffmpeg_does_not_hang() {
        let script = "#!/bin/sh\nhead -c 300000 /dev/zero >&2\nhead -c 300000 /dev/zero\n";
        let Some((_folder, ffmpeg)) = program(script) else {
            return;
        };
        let out = ffmpeg
            .run(["-i"], LIMIT, &Cancel::default())
            .expect("it runs to its end");
        assert_eq!((out.stdout.len(), out.stderr.len()), (300_000, 300_000));
        assert!(out.ok);
    }

    /// Files that do not say how long they are, as streams and some cameras leave them.
    #[test]
    fn ffmpeg_tells_the_length_that_headers_do_not() {
        let Some(ffmpeg) = Ffmpeg::find() else {
            eprintln!("not checked: ffmpeg is not installed");
            return;
        };
        let folder = tempfile::tempdir().expect("a temporary folder can be made");
        for (name, options) in [
            (
                "fragments.mp4",
                "-c:v mpeg4 -g 5 -movflags frag_keyframe+empty_moov+default_base_moof",
            ),
            ("live.webm", "-c:v libvpx -deadline realtime -live 1"),
            ("disc.mpg", "-c:v mpeg2video"),
        ] {
            let path = folder.path().join(name);
            let made = std::process::Command::new(&ffmpeg.ffmpeg)
                .args(["-nostdin", "-v", "error", "-f", "lavfi", "-i"])
                .arg("testsrc=size=320x180:rate=25:duration=3")
                .args(options.split(' '))
                .arg(&path)
                .status()
                .expect("ffmpeg runs");
            assert!(made.success(), "ffmpeg could not make {name}");
            let ms = ffmpeg.duration_ms(&path, &Cancel::default());
            assert!(
                ms.is_some_and(|ms| ms.abs_diff(3000) <= 60),
                "{name}: {ms:?}"
            );
        }
        let nothing = folder.path().join("nothing.mp4");
        std::fs::write(&nothing, b"not a video").expect("the test can write a file");
        assert_eq!(ffmpeg.duration_ms(&nothing, &Cancel::default()), None);
    }

    #[test]
    fn frames_of_any_shape_are_read() {
        let mut stream = b"YUV4MPEG2 W6 H4 F30:1 Ip A1:1 C420mpeg2\n".to_vec();
        for shade in [10u8, 20] {
            stream.extend(b"FRAME\n");
            stream.extend([shade; 24]);
            stream.extend([shade + 1; 6]);
            stream.extend([shade + 2; 6]);
        }
        let frames = y4m(&stream);
        assert_eq!(frames.len(), 2);
        assert_eq!(frames[1].size, (6, 4));
        assert_eq!(frames[1].luma.data, [20; 24]);
        assert_eq!(frames[1].colour[1].data, [22; 6]);
        // Cut short, the whole frames still count; nonsense gives none.
        assert_eq!(y4m(&stream[..stream.len() - 1]).len(), 1);
        assert!(y4m(b"").is_empty());
        assert!(y4m(b"YUV4MPEG2 W0 H99999999999\nFRAME\n").is_empty());
    }
}
