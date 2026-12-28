//! A recording under way, handed over while the user talks and turned into text after the stop.
//!
//! Every recording is heard whole, in one request once it has ended. The speech engine hears a recording at once or
//! not at all, so a long one takes a while: about 50 seconds for four and a half minutes on the development PC.
//!
//! Hearing a long recording in pieces is built here too, and switched off (`IN_PIECES` says why). The recording is
//! cut, each piece is heard as soon as it is cut, and only the last one is left when the user stops. A machine keeps
//! nothing: a piece is an ordinary request that also asks when each word was said, and the pieces are joined here.
//!
//! A word cut through comes out as another word, and a sentence cut in two gets a full stop and a capital. So the
//! pieces overlap by some seconds, and each hands over to the next well inside what both have heard. Which piece a
//! word comes from is told by when it was said and never by what it is, so a word said twice stays twice. Whenever
//! the pieces cannot be trusted to make the text, the whole recording is heard in one request after all.

use crate::{ClientCore, CommandResult, RECORDING_RATE};
use data_encoding::BASE64;
use futures_util::future::BoxFuture;
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    ops::Range,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::Duration,
};
use tokio::{
    sync::{oneshot, watch},
    task::JoinHandle,
};
use uuid::Uuid;

/// Whether a long recording is heard in pieces while it goes on. Switched off, each is heard whole once it has ended.
///
/// Off, because the speech engine leaves out a stretch when a piece begins in the middle of speech: 144 cuts through
/// real recordings lost 77 words, up to 13 in a row, and added 3. The joining was right, and no length, overlap or pause
/// was surely free of it. The `real_` tests below decide before this is switched on.
const IN_PIECES: bool = false;
/// How long a recording may last, in seconds.
const MOST_SECS: u32 = 300;
/// The same with a machine from before, which refuses a longer one.
const MOST_SECS_BEFORE: u32 = 120;

/// A piece that failed is sent again this soon the first few times, and less often after that.
const AGAIN_SOON: Duration = Duration::from_secs(2);
const SOON_TIMES: u32 = 5;
const AGAIN_LATER: Duration = Duration::from_secs(10);

const NOTHING_HEARD: &str = "Nothing was heard in that recording.";
const COULD_NOT: &str = "The recording could not be turned into text.";
const UNREADABLE: &str = "The recording could not be read.";
const GONE: &str = "That recording is no longer here.";

/// Where a recording is cut and how far its pieces overlap, in seconds. `real_best_cuts` measures other values.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Cuts {
    /// How much is recorded since the last cut before the next one is looked for.
    least: f64,
    /// How much at most, when there is no pause to cut in.
    most: f64,
    /// How long it is quiet for a pause.
    pause: f64,
    /// How long before a cut the next piece begins, at least.
    overlap: f64,
    /// How much of a piece is not trusted at either end.
    edge: f64,
}

const CUTS: Cuts = Cuts { least: 15.0, most: 25.0, pause: 0.5, overlap: 4.0, edge: 1.0 };

/// Loudness is taken over 100 ms at a time.
const STEP: usize = RECORDING_RATE as usize / 10;
/// A step is quiet under this part of how loud the piece's loud parts are.
const QUIET: f32 = 0.15;
/// Where there is no pause, the quietest stretch of this many steps does instead.
const LULL: usize = 4;
/// A cut without a pause looks for one in this many steps, and the start of a piece in this many.
const CUT_WITHIN: usize = 100;
const START_WITHIN: usize = 10;
/// The seam leaves out a piece's first and last word where at least this much is left to put it in, in seconds. It
/// is well over the 0.16 s that two pieces' times for one word may lie apart, so a seam never falls between those.
const ROOM: f64 = 0.5;

fn in_steps(seconds: f64) -> usize {
    (seconds * 10.0).round() as usize
}

fn in_samples(seconds: f64) -> usize {
    (seconds * f64::from(RECORDING_RATE)).round() as usize
}

fn in_seconds(samples: usize) -> f64 {
    samples as f64 / f64::from(RECORDING_RATE)
}

/// What a machine heard, with the words only where their times were asked for.
#[derive(Clone, Debug, Default, Deserialize)]
struct Heard {
    #[serde(default)]
    text: String,
    #[serde(default)]
    words: Vec<Word>,
}

/// One word, with the punctuation after it, and when it began, in seconds.
#[derive(Clone, Debug, PartialEq, Deserialize)]
struct Word {
    w: String,
    start: f64,
}

/// What hears a recording: the machine a project is on, or a stand-in in the tests.
trait Machine: Send + Sync + 'static {
    /// Whether it takes five minutes, and gives the times of the words.
    fn takes_pieces(&self) -> BoxFuture<'_, bool>;
    /// Hears the samples at `range` of the recording: a piece with the times of its words, or the whole of it plain.
    fn hear(&self, range: Range<usize>, samples: Vec<i16>, times: bool) -> BoxFuture<'_, CommandResult<Heard>>;
}

/// The machine a project is on.
struct Place {
    core: Arc<ClientCore>,
    project: Uuid,
    /// It takes pieces, so it reads what is packed with Opus, whatever it did before it was updated.
    pieces: AtomicBool,
}

impl Machine for Place {
    fn takes_pieces(&self) -> BoxFuture<'_, bool> {
        Box::pin(async move {
            let Ok(access) = self.core.reach().await else { return false };
            let Ok(machine) = self.core.link.machine_of_project(&access, self.project).await else { return false };
            let pieces = self.core.link.takes_pieces(&access, &machine).await;
            self.pieces.store(pieces, Ordering::SeqCst);
            pieces
        })
    }

    fn hear(&self, _range: Range<usize>, samples: Vec<i16>, times: bool) -> BoxFuture<'_, CommandResult<Heard>> {
        Box::pin(async move {
            let path = format!("/v1/projects/{}/voice/transcribe", self.project);
            let answer = if self.pieces.load(Ordering::SeqCst) {
                // Five minutes of plain samples are more than a sealed message holds, so they are always packed.
                let packed = tokio::task::spawn_blocking(move || packed(&samples)).await.ok().flatten().ok_or(COULD_NOT)?;
                let mut body = json!({ "opus": packed, "rate": RECORDING_RATE });
                if times {
                    body["words"] = Value::Bool(true);
                }
                self.core.cards("POST", &path, Some(body)).await?
            } else {
                let bytes: Vec<u8> = samples.iter().flat_map(|sample| sample.to_le_bytes()).collect();
                self.core.heard(&self.project.to_string(), &path, BASE64.encode(&bytes)).await?
            };
            serde_json::from_value(answer).map_err(|_| COULD_NOT.to_string())
        })
    }
}

/// 16-bit little-endian samples in base64, as the page hands them over.
pub(crate) fn samples_of(audio: &str) -> Option<Vec<i16>> {
    let bytes = BASE64.decode(audio.as_bytes()).ok()?;
    Some(bytes.chunks_exact(2).map(|pair| i16::from_le_bytes([pair[0], pair[1]])).collect())
}

/// Samples packed with Opus, in base64, as a machine takes them.
pub(crate) fn packed(samples: &[i16]) -> Option<String> {
    let samples: Vec<f32> = samples.iter().map(|&sample| f32::from(sample) / 32768.0).collect();
    unimatrix_speech_codec::pack(&samples, RECORDING_RATE).map(|packed| BASE64.encode(&packed))
}

/// What was recorded so far.
#[derive(Default)]
struct Sound {
    samples: Vec<i16>,
    /// How loud each whole step of it is.
    levels: Vec<f32>,
    /// The user has stopped, so no more comes.
    ended: bool,
}

impl Sound {
    fn add(&mut self, samples: &[i16]) {
        self.samples.extend_from_slice(samples);
        let known = self.levels.len() * STEP;
        self.levels.extend(self.samples[known..].chunks_exact(STEP).map(level));
    }
}

fn level(samples: &[i16]) -> f32 {
    let sum: f64 = samples.iter().map(|&sample| f64::from(sample).powi(2)).sum();
    (sum / samples.len().max(1) as f64).sqrt() as f32
}

/// How loud the loud parts are: nine steps in ten are quieter.
fn loud(levels: &[f32]) -> f32 {
    let mut sorted = levels.to_vec();
    sorted.sort_by(f32::total_cmp);
    sorted.get(sorted.len() * 9 / 10).copied().unwrap_or_default()
}

/// The middle of the quietest stretch of `LULL` steps in `range`, in samples.
fn lull(levels: &[f32], range: Range<usize>) -> usize {
    let loudness = |first: usize| levels[first..(first + LULL).min(levels.len())].iter().sum::<f32>();
    let last = range.end.saturating_sub(LULL).max(range.start);
    let first = (range.start..=last).min_by(|a, b| loudness(*a).total_cmp(&loudness(*b))).unwrap_or(range.start);
    (first + LULL / 2) * STEP
}

/// One piece ends at `at`, and the next begins at `next`, before it. In samples.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Cut {
    at: usize,
    next: usize,
}

impl Cuts {
    /// The next cut of a recording, once enough of it is there: the last one was at `last`, and the piece to be cut
    /// began at `from`. It is the same however much more has been recorded meanwhile.
    fn next(&self, levels: &[f32], from: usize, last: usize) -> Option<Cut> {
        let (from, last, pause) = (from / STEP, last / STEP, in_steps(self.pause));
        let (least, most) = (last + in_steps(self.least), last + in_steps(self.most));
        let paused = (least..=most.min(levels.len())).find(|&now| {
            let quiet = QUIET * loud(&levels[from..now]);
            levels[now - pause..now].iter().all(|level| *level < quiet)
        });
        let at = match paused {
            Some(now) => now * STEP - pause * STEP / 2,
            None if levels.len() >= most => lull(levels, most.saturating_sub(CUT_WITHIN).max(from)..most),
            None => return None,
        };
        let start = (at / STEP).saturating_sub(in_steps(self.overlap));
        Some(Cut { at, next: lull(levels, start.saturating_sub(START_WITHIN)..start) })
    }
}

/// One piece as it was heard: where it lies in the recording, and its words, all in seconds of the whole recording.
#[derive(Debug)]
struct Piece {
    from: f64,
    to: f64,
    words: Vec<Word>,
}

impl Piece {
    /// `words` as they came from the machine, with their times in the piece at `range`.
    fn new(range: &Range<usize>, mut words: Vec<Word>) -> Self {
        let from = in_seconds(range.start);
        for word in &mut words {
            word.start += from;
        }
        Self { from, to: in_seconds(range.end), words }
    }
}

/// Where one piece hands over to the next: the middle of the widest stretch in which neither has a word begin, away
/// from the ends of both.
fn seam(earlier: &Piece, later: &Piece, edge: f64) -> f64 {
    let (mut low, mut high) = (later.from + edge, earlier.to - edge);
    if low >= high {
        return (low + high) / 2.0;
    }
    // A piece begins with a capital and ends with a full stop, also in the middle of a sentence. So its first and its
    // last word come from the other piece, unless silence leaves no room for that.
    let first = later.words.first().map_or(low, |word| word.start.max(low));
    let last = earlier.words.last().map_or(high, |word| word.start.min(high));
    if last - first >= ROOM {
        (low, high) = (first, last);
    }
    let mut starts: Vec<f64> = earlier.words.iter().chain(&later.words).map(|word| word.start).filter(|start| (low..=high).contains(start)).collect();
    starts.extend([low, high]);
    starts.sort_by(f64::total_cmp);
    let widest = starts.windows(2).max_by(|a, b| (a[1] - a[0]).total_cmp(&(b[1] - b[0])));
    widest.map_or((low + high) / 2.0, |stretch| (stretch[0] + stretch[1]) / 2.0)
}

/// The words of all the pieces, each once. One that begins before a seam comes from the piece before it, and the rest
/// from the piece after it.
fn joined(pieces: &[Piece], edge: f64) -> Vec<&Word> {
    let mut words = Vec::new();
    let mut from = f64::NEG_INFINITY;
    for (index, piece) in pieces.iter().enumerate() {
        let to = pieces.get(index + 1).map_or(f64::INFINITY, |next| seam(piece, next, edge));
        words.extend(piece.words.iter().filter(|word| from <= word.start && word.start < to));
        from = to;
    }
    words
}

fn text_of<'a>(words: impl IntoIterator<Item = &'a Word>) -> String {
    words.into_iter().map(|word| word.w.as_str()).collect::<Vec<_>>().join(" ")
}

/// A recording under way, held whole in memory. Dropped, nothing more of it is sent, and what a machine still answers
/// goes nowhere.
pub(crate) struct Recording {
    sound: watch::Sender<Sound>,
    text: JoinHandle<CommandResult<String>>,
}

impl Recording {
    /// Starts one, and gives the seconds it may last as soon as its machine has said. With `cuts` it is heard in pieces
    /// where the machine can, and without them whole.
    fn start(machine: impl Machine, cuts: Option<Cuts>) -> (Self, oneshot::Receiver<u32>) {
        let (sound, recorded) = watch::channel(Sound::default());
        let (most, lasts) = oneshot::channel();
        let text = tokio::spawn(listen(machine, recorded, most, cuts));
        (Self { sound, text }, lasts)
    }

    fn add(&self, samples: &[i16]) {
        self.sound.send_modify(|sound| sound.add(samples));
    }

    /// Ends it and waits for its text.
    async fn finish(mut self) -> CommandResult<String> {
        self.sound.send_modify(|sound| sound.ended = true);
        (&mut self.text).await.unwrap_or_else(|_| Err(COULD_NOT.to_string()))
    }
}

impl Drop for Recording {
    fn drop(&mut self) {
        self.text.abort();
    }
}

/// Follows a recording from its start to its end, and gives its text.
async fn listen(machine: impl Machine, mut sound: watch::Receiver<Sound>, most: oneshot::Sender<u32>, cuts: Option<Cuts>) -> CommandResult<String> {
    let pieces = machine.takes_pieces().await;
    let _ = most.send(if pieces { MOST_SECS } else { MOST_SECS_BEFORE });
    let text = match cuts {
        Some(cuts) if pieces => in_pieces(&machine, &mut sound, cuts).await,
        _ => None,
    };
    let text = match text {
        Some(text) => text,
        None => whole(&machine, &mut sound).await?,
    };
    match text.trim() {
        "" => Err(NOTHING_HEARD.to_string()),
        text => Ok(text.to_string()),
    }
}

/// The whole recording in one request once it has ended.
async fn whole(machine: &impl Machine, sound: &mut watch::Receiver<Sound>) -> CommandResult<String> {
    if sound.wait_for(|sound| sound.ended).await.is_err() {
        return Err(GONE.to_string());
    }
    let samples = sound.borrow().samples.clone();
    machine.hear(0..samples.len(), samples, false).await.map(|heard| heard.text)
}

/// Hears a recording piece by piece while it goes on, and joins them. `None` when it is to be heard whole: it was too
/// short to be cut, or a piece did not come through.
async fn in_pieces(machine: &impl Machine, sound: &mut watch::Receiver<Sound>, cuts: Cuts) -> Option<String> {
    let mut heard: Vec<Piece> = Vec::new();
    // Where the piece that comes next begins, and where the last cut was, in samples.
    let (mut from, mut last) = (0, 0);
    loop {
        let ready = {
            let sound = sound.borrow_and_update();
            let end = sound.samples.len();
            // After the stop, what is left is one piece where it fits in one.
            let cut = if sound.ended && end - last <= in_samples(cuts.most) { None } else { cuts.next(&sound.levels, from, last) };
            if cut.is_none() && !sound.ended {
                None
            } else if cut.is_none() && heard.is_empty() {
                return None;
            } else {
                let range = from..cut.map_or(end, |cut| cut.at);
                Some((range.clone(), sound.samples[range].to_vec(), cut))
            }
        };
        let Some((range, samples, cut)) = ready else {
            sound.changed().await.ok()?;
            continue;
        };
        let words = words_of(machine, sound, &range, samples).await?;
        heard.push(Piece::new(&range, words));
        match cut {
            Some(cut) => (from, last) = (cut.next, cut.at),
            // However quiet the last piece was, it was heard like the others.
            None => return Some(text_of(joined(&heard, cuts.edge))),
        }
    }
}

/// The words of one piece. It is sent again when it failed, as long as the recording goes on and once more after the
/// stop. An answer that takes long is waited for. `None` when it failed for good, or its words have no times.
async fn words_of(machine: &impl Machine, sound: &mut watch::Receiver<Sound>, range: &Range<usize>, samples: Vec<i16>) -> Option<Vec<Word>> {
    let mut tries = 0;
    loop {
        let ended = sound.borrow().ended;
        if let Ok(heard) = machine.hear(range.clone(), samples.clone(), true).await {
            let timed = heard.text.trim().is_empty() || !heard.words.is_empty();
            return timed.then_some(heard.words);
        }
        tries += 1;
        if ended && tries > 1 {
            return None;
        }
        // The stop ends the wait.
        let wait = if tries <= SOON_TIMES { AGAIN_SOON } else { AGAIN_LATER };
        let gone = matches!(tokio::time::timeout(wait, sound.wait_for(|sound| sound.ended)).await, Ok(Err(_)));
        if gone {
            return None;
        }
    }
}

/// The page's side: it hands over the audio as it comes, and gets one text back. Each recording has a number the page
/// gives it, and a call with another number than the one under way does nothing.
impl ClientCore {
    /// Starts a recording that the project's machine hears, in place of any left over, and gives the seconds it may last.
    pub async fn recording_start(self: &Arc<Self>, id: u32, project_id: Uuid) -> u32 {
        let machine = Place { core: self.clone(), project: project_id, pieces: AtomicBool::new(false) };
        self.record(id, machine, IN_PIECES.then_some(CUTS)).await
    }

    async fn record(&self, id: u32, machine: impl Machine, cuts: Option<Cuts>) -> u32 {
        let (recording, lasts) = Recording::start(machine, cuts);
        *self.recording.lock().expect("recording lock") = Some((id, recording));
        // Cancelled before its machine said: how long no longer matters.
        lasts.await.unwrap_or(MOST_SECS_BEFORE)
    }

    /// Takes in the next of the recording: 16 kHz mono 16-bit samples, in base64.
    pub async fn recording_add(&self, id: u32, audio: String) -> CommandResult<()> {
        let samples = samples_of(&audio).ok_or(UNREADABLE)?;
        if let Some((known, recording)) = self.recording.lock().expect("recording lock").as_ref() {
            if *known == id {
                recording.add(&samples);
            }
        }
        Ok(())
    }

    /// Ends the recording and gives its text. The next one can start meanwhile.
    pub async fn recording_finish(&self, id: u32) -> CommandResult<String> {
        self.taken_recording(id).ok_or(GONE)?.finish().await
    }

    /// Throws the recording away.
    pub async fn recording_cancel(&self, id: u32) {
        drop(self.taken_recording(id));
    }

    fn taken_recording(&self, id: u32) -> Option<Recording> {
        let mut recording = self.recording.lock().expect("recording lock");
        recording.take_if(|(known, _)| *known == id).map(|(_, recording)| recording)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{tests::TestClient, Session};
    use proptest::prelude::*;
    use std::{
        collections::HashMap,
        io::{Read, Write},
        path::PathBuf,
        process::{Child, ChildStdin, ChildStdout, Command, Stdio},
        sync::{atomic::AtomicUsize, Mutex},
        time::Instant,
    };
    use tokio::{sync::Semaphore, time::sleep};

    // ----- what was said, and what a speech engine makes of it -----------------------------------------

    /// One word as it was said, in seconds of the recording, and how much too early the engine times it in the even
    /// and in the odd pieces.
    #[derive(Clone, Debug)]
    struct Said {
        w: String,
        start: f64,
        end: f64,
        early: [f64; 2],
    }

    /// A text said evenly, 0.4 s a word, with a rest after some of its words, by their index.
    fn say(text: &str, rests: &[(usize, f64)]) -> Vec<Said> {
        let mut start = 0.3;
        text.split(' ')
            .enumerate()
            .map(|(index, w)| {
                let said = Said { w: w.into(), start, end: start + 0.36, early: [0.0, 0.08] };
                start += 0.4 + rests.iter().find(|(after, _)| *after == index).map_or(0.0, |(_, rest)| *rest);
                said
            })
            .collect()
    }

    /// `count` words that are all different.
    fn numbered(count: usize) -> String {
        (0..count).map(|n| format!("w{n}")).collect::<Vec<_>>().join(" ")
    }

    /// When a recording of it ends.
    fn end_of(said: &[Said]) -> f64 {
        said.last().map_or(0.0, |word| word.end) + 0.3
    }

    /// What the engine hears in one stretch: a word cut through comes out as another word, the first word gets a capital
    /// and the last a full stop, and times are up to 0.08 s too early.
    fn engine(said: &[Said], range: &Range<usize>, odd: bool) -> Vec<Word> {
        let (from, to) = (in_seconds(range.start), in_seconds(range.end));
        let mut words: Vec<Word> = said
            .iter()
            .filter(|word| word.end > from && word.start < to)
            .map(|word| Word {
                w: if word.start >= from && word.end <= to { word.w.clone() } else { "projects".into() },
                start: (word.start - word.early[usize::from(odd)] - from).max(0.0),
            })
            .collect();
        if let Some(first) = words.first_mut() {
            first.w = first.w[..1].to_uppercase() + &first.w[1..];
        }
        if let Some(last) = words.last_mut() {
            last.w.push('.');
        }
        words
    }

    /// The text of the whole recording heard at once.
    fn heard_whole(said: &[Said]) -> String {
        text_of(&engine(said, &(0..in_samples(end_of(said))), false))
    }

    /// The text of it cut at one point, the next piece beginning `overlap` before that.
    fn heard_in_two(said: &[Said], at: f64, overlap: f64) -> (String, f64) {
        let ranges = [0..in_samples(at), in_samples(at - overlap)..in_samples(end_of(said))];
        let pieces: Vec<Piece> = ranges.iter().enumerate().map(|(index, range)| Piece::new(range, engine(said, range, index % 2 == 1))).collect();
        (text_of(joined(&pieces, CUTS.edge)), seam(&pieces[0], &pieces[1], CUTS.edge))
    }

    // ----- joining ---------------------------------------------------------------------------------------

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(512))]
        /// Cut anywhere, in a word too, and with equal words side by side: the text is what one hearing of the whole
        /// gives, word for word, with the same full stops and capitals.
        #[test]
        fn every_word_comes_once_wherever_the_cuts_fall(
            words in proptest::collection::vec((0..4usize, 0.2..0.6f64, 0.0..0.9f64, (0.0..=0.08f64, 0.0..=0.08f64)), 2..400),
            rests in any::<bool>(),
            cuts in proptest::collection::vec((15.0..25.0f64, 4.0..=5.0f64), 14),
        ) {
            let mut start = 0.3;
            let said: Vec<Said> = words
                .iter()
                .map(|&(word, after, rest, (even, odd))| {
                    let w = ["very", "cart", "Robin", "again,"][word].to_string();
                    let said = Said { w, start, end: start + (after * 0.9).min(0.5), early: [even, odd] };
                    // The words begin at least 0.2 s apart. Some speakers rest now and then, and some never do.
                    start += after + if rests && rest > 0.5 { rest } else { 0.0 };
                    said
                })
                .collect();
            let end = end_of(&said);
            let mut pieces: Vec<Piece> = Vec::new();
            let mut add = |from: f64, to: f64| {
                let range = in_samples(from)..in_samples(to);
                let words = engine(&said, &range, pieces.len() % 2 == 1);
                pieces.push(Piece::new(&range, words));
            };
            let (mut from, mut last) = (0.0, 0.0);
            for (after, overlap) in cuts {
                let at = last + after;
                if at >= end {
                    break;
                }
                add(from, at);
                (from, last) = (at - overlap, at);
            }
            add(from, end);
            prop_assert_eq!(text_of(joined(&pieces, CUTS.edge)), heard_whole(&said));
        }
    }

    #[test]
    fn the_same_word_said_twice_stays_twice() {
        // Nothing but the same word, so only its times tell one from the next.
        let said = say(&["very"; 75].join(" "), &[]);
        for tenth in 150..250 {
            let (text, _) = heard_in_two(&said, f64::from(tenth) / 10.0, 4.4);
            assert_eq!(text, heard_whole(&said), "cut at {tenth} tenths");
            assert_eq!(text.split(' ').count(), 75);
        }
        let said = say(&format!("{} it is very, very good that {}", numbered(38), numbered(20)), &[]);
        for tenth in 150..250 {
            let (text, _) = heard_in_two(&said, f64::from(tenth) / 10.0, 4.4);
            assert!(text.contains(" it is very, very good that "), "cut at {tenth} tenths: {text}");
        }
    }

    #[test]
    fn a_word_across_the_seam_comes_once() {
        let mut said = say(&format!("{} deliberately {}", numbered(42), numbered(20)), &[(42, 1.5)]);
        // Drawn out: from 17.1 s to 18.9 s, with the next word at 19 s.
        said[42].end = said[42].start + 1.8;
        let (text, seam) = heard_in_two(&said, 20.4, 4.2);
        assert!(said[42].start < seam && seam < said[42].end, "the seam at {seam} is in the word");
        assert_eq!(text, heard_whole(&said));
        assert_eq!(text.matches("deliberately").count(), 1);
    }

    #[test]
    fn a_pause_inside_a_sentence_leaves_no_full_stop_or_capital() {
        let text = format!("{} the download stopped because the hub was full {}", numbered(38), numbered(20));
        for rest in [0.6, 1.0, 1.6, 2.2] {
            let said = say(&text, &[(40, rest)]);
            let quiet = said[40].end..said[41].start;
            // Cut right after the pause was long enough, in its middle, and at its end.
            for at in [quiet.start + 0.25, (quiet.start + quiet.end) / 2.0, quiet.end - 0.05] {
                let earlier = 0..in_samples(at);
                assert!(text_of(&engine(&said, &earlier, false)).ends_with("stopped."), "alone it ends in a full stop");
                let (joined, _) = heard_in_two(&said, at, 4.4);
                assert!(joined.contains("the download stopped because the hub"), "a rest of {rest} s cut at {at}: {joined}");
                assert_eq!(joined, heard_whole(&said));
            }
        }
    }

    // ----- cutting ---------------------------------------------------------------------------------------

    /// Sound this loud all along, but for the stretches given with a loudness of their own.
    fn sound(seconds: f64, loudness: i16, but: &[(Range<f64>, i16)]) -> Vec<i16> {
        let mut samples = vec![loudness; in_samples(seconds)];
        for (range, loudness) in but {
            samples[in_samples(range.start)..in_samples(range.end)].fill(*loudness);
        }
        // Back and forth, as sound goes.
        samples.iter_mut().skip(1).step_by(2).for_each(|sample| *sample = -*sample);
        samples
    }

    fn levels(samples: &[i16]) -> Vec<f32> {
        let mut sound = Sound::default();
        // In blocks that do not fall on the steps.
        samples.chunks(7_000).for_each(|block| sound.add(block));
        assert_eq!(sound.levels.len(), samples.len() / STEP);
        sound.levels
    }

    #[test]
    fn a_piece_ends_in_a_pause_when_there_is_one() {
        // A pause too early, one too short, and the one to cut in.
        let levels = levels(&sound(40.0, 8_000, &[(12.0..12.6, 100), (15.5..15.8, 100), (17.0..17.8, 100)]));
        let cut = CUTS.next(&levels, 0, 0).unwrap();
        assert_eq!(cut.at, in_samples(17.25), "in the middle of the pause as far as it was known");
        assert_eq!(cut.next, in_samples(12.4), "the next piece begins in a pause too");
        // Made as soon as the pause was long enough, and the same later on.
        assert_eq!(CUTS.next(&levels[..174], 0, 0), None);
        assert_eq!(CUTS.next(&levels[..175], 0, 0), Some(cut));
        // Nothing to cut before enough came after it.
        assert_eq!(CUTS.next(&levels, cut.next, cut.at), None);
    }

    #[test]
    fn speech_without_a_pause_is_cut_at_its_longest() {
        let levels = levels(&sound(60.0, 8_000, &[(11.0..11.4, 5_000), (20.0..20.4, 5_000)]));
        assert_eq!(CUTS.next(&levels[..249], 0, 0), None);
        let cut = CUTS.next(&levels[..250], 0, 0).unwrap();
        assert_eq!(cut.at, in_samples(20.2), "at its quietest in the last ten seconds");
        assert_eq!(CUTS.next(&levels, 0, 0), Some(cut));
        let overlap = in_seconds(cut.at - cut.next);
        assert!((CUTS.overlap..=CUTS.overlap + 1.0).contains(&overlap), "{overlap}");
        let next = CUTS.next(&levels, cut.next, cut.at).unwrap();
        assert!(next.at >= cut.at + in_samples(CUTS.least) && next.at <= cut.at + in_samples(CUTS.most), "{next:?}");
    }

    // ----- a recording from start to end -----------------------------------------------------------------

    /// One request a stand-in got.
    #[derive(Clone, Debug, PartialEq)]
    struct Asked {
        range: Range<usize>,
        times: bool,
        at: tokio::time::Instant,
    }

    /// A machine that heard `said`, and what was asked of it.
    #[derive(Default)]
    struct Stand {
        said: Vec<Said>,
        /// It is from before there were pieces.
        before: bool,
        /// It answers the words without their times.
        untimed: bool,
        /// How many more pieces fail, and whether the whole recording does.
        failing: AtomicUsize,
        whole_fails: bool,
        /// Each answer waits for a permit.
        gate: Option<Semaphore>,
        asked: Mutex<Vec<Asked>>,
    }

    impl Stand {
        fn new(said: Vec<Said>) -> Self {
            Self { said, ..Default::default() }
        }

        /// What the microphone took in: loud where a word is, and quiet between them.
        fn audio(&self) -> Vec<i16> {
            let words: Vec<(Range<f64>, i16)> = self.said.iter().map(|word| (word.start..word.end, 8_000)).collect();
            sound(end_of(&self.said), 100, &words)
        }

        fn asked(&self) -> Vec<(Range<usize>, bool)> {
            self.asked.lock().unwrap().iter().map(|asked| (asked.range.clone(), asked.times)).collect()
        }
    }

    impl Machine for Arc<Stand> {
        fn takes_pieces(&self) -> BoxFuture<'_, bool> {
            Box::pin(async move { !self.before })
        }

        fn hear(&self, range: Range<usize>, samples: Vec<i16>, times: bool) -> BoxFuture<'_, CommandResult<Heard>> {
            Box::pin(async move {
                assert_eq!(range.len(), samples.len());
                let odd = {
                    let mut asked = self.asked.lock().unwrap();
                    asked.push(Asked { range: range.clone(), times, at: tokio::time::Instant::now() });
                    times && asked.len() % 2 == 0
                };
                if let Some(gate) = &self.gate {
                    gate.acquire().await.unwrap().forget();
                }
                let left = self.failing.load(Ordering::SeqCst);
                if times {
                    self.failing.store(left.saturating_sub(1), Ordering::SeqCst);
                }
                let fails = if times { left > 0 } else { self.whole_fails };
                if fails {
                    return Err("DESK is not answering.".to_string());
                }
                let words = engine(&self.said, &range, odd);
                Ok(Heard { text: text_of(&words), words: if times && !self.untimed { words } else { Vec::new() } })
            })
        }
    }

    /// Records it all, a second at a time as the page hands it over.
    async fn talk(recording: &Recording, stand: &Stand) {
        for second in stand.audio().chunks(RECORDING_RATE as usize) {
            sleep(Duration::from_secs(1)).await;
            recording.add(second);
        }
    }

    /// Records it in pieces, and gives its text.
    async fn recorded(stand: &Arc<Stand>) -> CommandResult<String> {
        let (recording, _lasts) = Recording::start(stand.clone(), Some(CUTS));
        talk(&recording, stand).await;
        recording.finish().await
    }

    #[tokio::test(start_paused = true)]
    async fn a_short_recording_goes_whole_as_before() {
        // Under the shortest piece with a pause in it, and under the longest without one.
        for said in [say(&numbered(30), &[(20, 0.8)]), say(&numbered(60), &[])] {
            let stand = Arc::new(Stand::new(said));
            assert_eq!(recorded(&stand).await, Ok(heard_whole(&stand.said)));
            assert_eq!(stand.asked(), [(0..stand.audio().len(), false)], "one request, and no times asked for");
        }
        // Silence is asked about like anything else, and said to be silence.
        let silent = Arc::new(Stand::default());
        assert_eq!(recorded(&silent).await, Err(NOTHING_HEARD.to_string()));
        assert_eq!(silent.asked().len(), 1);
    }

    /// Two minutes with a rest here and there, and a long stretch without one.
    fn two_minutes() -> Vec<Said> {
        say(&numbered(290), &[(20, 0.7), (45, 0.9), (60, 0.6), (95, 1.4), (240, 0.8), (285, 0.7)])
    }

    #[tokio::test(start_paused = true)]
    async fn pieces_go_while_it_is_recorded_and_join_in_order() {
        let stand = Arc::new(Stand::new(two_minutes()));
        let (recording, lasts) = Recording::start(stand.clone(), Some(CUTS));
        assert_eq!(lasts.await, Ok(300));
        talk(&recording, &stand).await;
        sleep(Duration::from_millis(100)).await;
        let before_the_stop = stand.asked().len();
        assert!(before_the_stop >= 4, "{before_the_stop} pieces were heard already");
        assert_eq!(recording.finish().await, Ok(heard_whole(&stand.said)));

        let asked = stand.asked();
        assert_eq!(asked.len(), before_the_stop + 1, "only the last piece was left");
        assert!(asked.iter().all(|(_, times)| *times), "and the whole was never sent");
        assert_eq!((asked[0].0.start, asked.last().unwrap().0.end), (0, stand.audio().len()));
        for pair in asked.windows(2) {
            let (earlier, later) = (&pair[0].0, &pair[1].0);
            assert!(earlier.start < later.start && later.start + in_samples(CUTS.overlap) <= earlier.end && earlier.end <= later.end, "{pair:?}");
        }
        // No piece is longer than the longest and what it overlaps.
        assert!(asked.iter().all(|(range, _)| range.len() <= in_samples(CUTS.most + CUTS.overlap + 1.0)), "{asked:?}");
    }

    /// A machine slower than the user talks still gets every piece in turn, and what is left after the stop is cut as well.
    #[tokio::test(start_paused = true)]
    async fn a_machine_that_falls_behind_gets_the_pieces_in_turn() {
        let stand = Arc::new(Stand { gate: Some(Semaphore::new(0)), ..Stand::new(two_minutes()) });
        let (recording, _lasts) = Recording::start(stand.clone(), Some(CUTS));
        talk(&recording, &stand).await;
        assert_eq!(stand.asked().len(), 1, "one at a time");
        stand.gate.as_ref().unwrap().add_permits(100);
        assert_eq!(recording.finish().await, Ok(heard_whole(&stand.said)));
        assert!(stand.asked().len() >= 5 && stand.asked().iter().all(|(_, times)| *times), "{:?}", stand.asked());
    }

    #[tokio::test(start_paused = true)]
    async fn a_failed_piece_is_tried_again() {
        let stand = Arc::new(Stand { failing: AtomicUsize::new(7), ..Stand::new(two_minutes()) });
        assert_eq!(recorded(&stand).await, Ok(heard_whole(&stand.said)));
        let asked = stand.asked.lock().unwrap().clone();
        assert!(asked[..8].iter().all(|again| again.range == asked[0].range) && asked[8].range != asked[0].range, "{asked:?}");
        let waits: Vec<u64> = asked[..8].windows(2).map(|pair| (pair[1].at - pair[0].at).as_secs()).collect();
        assert_eq!(waits, [2, 2, 2, 2, 2, 10, 10]);
        assert!(asked.iter().all(|asked| asked.times), "the whole was not needed");
    }

    #[tokio::test(start_paused = true)]
    async fn a_piece_that_never_lands_sends_the_whole_recording() {
        let failing = || AtomicUsize::new(usize::MAX);
        let stand = Arc::new(Stand { failing: failing(), ..Stand::new(two_minutes()) });
        let (recording, _lasts) = Recording::start(stand.clone(), Some(CUTS));
        talk(&recording, &stand).await;
        let before_the_stop = stand.asked();
        assert!(before_the_stop.iter().all(|(range, times)| *times && *range == before_the_stop[0].0), "the pieces behind it wait");
        assert_eq!(recording.finish().await, Ok(heard_whole(&stand.said)));
        let after = stand.asked()[before_the_stop.len()..].to_vec();
        assert_eq!(after, [(before_the_stop[0].0.clone(), true), (0..stand.audio().len(), false)], "once more, and then the whole");

        // Neither the last piece nor the whole gets through: why the whole did not is the answer.
        let stand = Arc::new(Stand { whole_fails: true, failing: failing(), ..Stand::new(two_minutes()) });
        assert_eq!(recorded(&stand).await, Err("DESK is not answering.".to_string()));
        assert_eq!(stand.asked().iter().filter(|(_, times)| !times).count(), 1, "the whole is sent once");
    }

    #[tokio::test(start_paused = true)]
    async fn words_without_their_times_send_the_whole_recording() {
        let stand = Arc::new(Stand { untimed: true, ..Stand::new(two_minutes()) });
        assert_eq!(recorded(&stand).await, Ok(heard_whole(&stand.said)));
        let asked = stand.asked();
        assert_eq!(asked.iter().map(|(_, times)| *times).collect::<Vec<_>>(), [true, false], "no other piece is tried");
        assert_eq!(asked[1].0, 0..stand.audio().len());
    }

    #[tokio::test(start_paused = true)]
    async fn a_machine_from_before_gets_two_minutes_and_the_whole() {
        let stand = Arc::new(Stand { before: true, ..Stand::new(two_minutes()) });
        let (recording, lasts) = Recording::start(stand.clone(), Some(CUTS));
        assert_eq!(lasts.await, Ok(120));
        talk(&recording, &stand).await;
        assert!(stand.asked().is_empty(), "nothing goes before the stop");
        assert_eq!(recording.finish().await, Ok(heard_whole(&stand.said)));
        assert_eq!(stand.asked(), [(0..stand.audio().len(), false)]);
    }

    /// As the App has it while `IN_PIECES` is off.
    #[tokio::test(start_paused = true)]
    async fn with_pieces_off_a_long_recording_goes_whole_and_may_last_five_minutes() {
        // Over four and a half minutes, with rests a piece would be cut in.
        let stand = Arc::new(Stand::new(say(&numbered(700), &[(50, 0.8), (400, 1.2)])));
        let (recording, lasts) = Recording::start(stand.clone(), None);
        assert_eq!(lasts.await, Ok(300));
        talk(&recording, &stand).await;
        sleep(Duration::from_secs(5)).await;
        assert!(stand.asked().is_empty(), "nothing is sent before the stop");
        assert_eq!(recording.finish().await, Ok(heard_whole(&stand.said)));
        assert_eq!(stand.asked(), [(0..stand.audio().len(), false)], "one request, and no times asked for");

        // Thrown away, it is never sent.
        let stand = Arc::new(Stand::new(two_minutes()));
        let (recording, _lasts) = Recording::start(stand.clone(), None);
        talk(&recording, &stand).await;
        drop(recording);
        sleep(Duration::from_secs(60)).await;
        assert!(stand.asked().is_empty(), "{:?}", stand.asked());
    }

    /// A client whose Task Hub is off and that has no machine, so nothing it does leaves this computer.
    fn alone() -> TestClient {
        TestClient::at("http://127.0.0.1:9", Session { hub_off: true, ..Session::default() })
    }

    fn in_base64(samples: &[i16]) -> String {
        BASE64.encode(&samples.iter().flat_map(|sample| sample.to_le_bytes()).collect::<Vec<u8>>())
    }

    #[tokio::test(start_paused = true)]
    async fn a_cancelled_recording_sends_nothing_more() {
        let client = alone();
        let stand = Arc::new(Stand { gate: Some(Semaphore::new(0)), ..Stand::new(two_minutes()) });
        assert_eq!(client.core.record(1, stand.clone(), Some(CUTS)).await, 300);
        client.core.recording_add(1, in_base64(&stand.audio())).await.unwrap();
        sleep(Duration::from_secs(1)).await;
        assert_eq!(stand.asked().len(), 1, "the first piece is being heard");
        // Another recording's number does nothing to this one.
        client.core.recording_cancel(2).await;
        assert!(client.core.recording_finish(2).await.is_err());
        assert!(client.core.recording.lock().unwrap().is_some());

        client.core.recording_cancel(1).await;
        stand.gate.as_ref().unwrap().add_permits(100);
        client.core.recording_add(1, in_base64(&stand.audio())).await.unwrap();
        sleep(Duration::from_secs(60)).await;
        assert_eq!(stand.asked().len(), 1, "no piece followed, and not the whole");
        assert_eq!(client.core.recording_finish(1).await, Err(GONE.to_string()));
    }

    #[tokio::test(start_paused = true)]
    async fn a_second_recording_starts_while_the_first_is_heard() {
        let client = alone();
        let first = Arc::new(Stand { gate: Some(Semaphore::new(0)), ..Stand::new(say("add it to the cart", &[])) });
        let second = Arc::new(Stand::new(say("and show it in the mail", &[])));
        client.core.record(1, first.clone(), None).await;
        client.core.recording_add(1, in_base64(&first.audio())).await.unwrap();
        let waiting = tokio::spawn({
            let core = client.core.clone();
            async move { core.recording_finish(1).await }
        });
        sleep(Duration::from_secs(1)).await;
        assert_eq!(client.core.record(2, second.clone(), None).await, 300);
        client.core.recording_add(2, in_base64(&second.audio())).await.unwrap();
        assert_eq!(client.core.recording_finish(2).await, Ok("And show it in the mail.".to_string()));
        assert!(!waiting.is_finished());
        first.gate.as_ref().unwrap().add_permits(1);
        assert_eq!(waiting.await.unwrap(), Ok("Add it to the cart.".to_string()));
    }

    /// With nobody to hear it a recording may last as long as with a machine from before, and its end says why there is
    /// no text.
    #[tokio::test]
    async fn a_recording_no_machine_hears_says_why() {
        let client = alone();
        assert_eq!(client.core.recording_start(1, Uuid::new_v4()).await, 120);
        assert_eq!(client.core.recording_add(1, "not base64!".into()).await, Err(UNREADABLE.to_string()));
        client.core.recording_add(1, in_base64(&sound(2.0, 8_000, &[]))).await.unwrap();
        assert_eq!(client.core.recording_finish(1).await, Err("The machine that holds this is not answering.".to_string()));
    }

    // ----- with the real speech program and model ------------------------------------------------------
    // These decide whether `IN_PIECES` may be switched on: `real_pieces_read_as_the_whole_recording` has to pass first.
    // While it is off, a round's check does not run them.
    //
    // These need `UNIMATRIX_SPEECH_HELPER`, the speech program this version builds, `UNIMATRIX_SPEECH_MODEL`, and
    // `UNIMATRIX_SPEECH_SAMPLES`, a folder of 16 kHz mono 16-bit WAV files. Run them one at a time, with --nocapture, and
    // only while nobody talks to an agent on this computer: two copies of the engine slow each other badly.

    fn var(name: &str) -> PathBuf {
        PathBuf::from(std::env::var_os(name).unwrap_or_else(|| panic!("{name} is not set")))
    }

    /// The speech program, running with its model, asked as the Bridge Service asks it.
    struct Program {
        child: Child,
        stdin: ChildStdin,
        stdout: ChildStdout,
    }

    impl Program {
        fn start() -> Self {
            let mut child = Command::new(var("UNIMATRIX_SPEECH_HELPER"))
                .arg(var("UNIMATRIX_SPEECH_MODEL"))
                .arg("--serve")
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .expect("the speech program starts");
            let (stdin, stdout) = (child.stdin.take().unwrap(), child.stdout.take().unwrap());
            let mut program = Self { child, stdin, stdout };
            assert_eq!(program.answer().0, 2, "it says it is ready");
            program
        }

        fn answer(&mut self) -> (u8, Vec<u8>) {
            let mut head = [0u8; 9];
            self.stdout.read_exact(&mut head).expect("an answer");
            assert_eq!(&head[..4], b"UMS1");
            let mut body = vec![0u8; u32::from_le_bytes(head[5..9].try_into().unwrap()) as usize];
            self.stdout.read_exact(&mut body).expect("a whole answer");
            (head[4], body)
        }

        fn ask(&mut self, samples: &[i16], times: bool) -> Vec<u8> {
            let bytes: Vec<u8> = samples.iter().flat_map(|sample| sample.to_le_bytes()).collect();
            self.stdin.write_all(&[u8::from(times)]).unwrap();
            self.stdin.write_all(&(bytes.len() as u32).to_le_bytes()).unwrap();
            self.stdin.write_all(&bytes).unwrap();
            self.stdin.flush().unwrap();
            let (kind, body) = self.answer();
            assert_eq!(kind, if times { 3 } else { 0 }, "{}", String::from_utf8_lossy(&body));
            body
        }

        fn plain(&mut self, samples: &[i16]) -> String {
            String::from_utf8(self.ask(samples, false)).unwrap().trim().to_string()
        }

        fn timed(&mut self, samples: &[i16]) -> Heard {
            serde_json::from_slice::<Vec<Heard>>(&self.ask(samples, true)).unwrap().remove(0)
        }

        /// One piece of a recording, heard and placed.
        fn piece(&mut self, samples: &[i16], range: &Range<usize>) -> Piece {
            Piece::new(range, self.timed(&samples[range.clone()]).words)
        }
    }

    impl Drop for Program {
        fn drop(&mut self) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }

    /// The WAV files by name, each as far as `most` seconds.
    fn recordings(most: f64) -> Vec<(String, Vec<i16>)> {
        let mut paths: Vec<PathBuf> = std::fs::read_dir(var("UNIMATRIX_SPEECH_SAMPLES")).unwrap().map(|entry| entry.unwrap().path()).filter(|path| path.extension().is_some_and(|kind| kind.eq_ignore_ascii_case("wav"))).collect();
        paths.sort();
        assert!(!paths.is_empty(), "no WAV file in the samples folder");
        paths
            .into_iter()
            .map(|path| {
                let bytes = std::fs::read(&path).unwrap();
                let number = |at: usize, long: usize| bytes[at..at + long].iter().rev().fold(0usize, |sum, byte| (sum << 8) | usize::from(*byte));
                // Each part of the file after its first 12 bytes has a name, a length and that many bytes.
                let (mut at, mut format, mut samples) = (12, None, None);
                while at + 8 <= bytes.len() && samples.is_none() {
                    let (name, long, body) = (&bytes[at..at + 4], number(at + 4, 4), at + 8);
                    match name {
                        b"fmt " => format = Some((number(body + 2, 2), number(body + 4, 4), number(body + 14, 2))),
                        b"data" => samples = Some(&bytes[body..body.saturating_add(long).min(bytes.len())]),
                        _ => {}
                    }
                    at = body + long + long % 2;
                }
                let name = path.file_name().unwrap().to_string_lossy().into_owned();
                assert_eq!(format, Some((1, RECORDING_RATE as usize, 16)), "{name} is not 16 kHz mono 16-bit");
                let mut samples: Vec<i16> = samples.expect("no samples in it").chunks_exact(2).map(|pair| i16::from_le_bytes([pair[0], pair[1]])).collect();
                samples.truncate(in_samples(most));
                (name, samples)
            })
            .collect()
    }

    /// Each recording as it is, with noise 10 dB under it, and with its pauses taken out.
    fn ways(recordings: Vec<(String, Vec<i16>)>) -> Vec<(String, Vec<i16>)> {
        recordings
            .into_iter()
            .flat_map(|(name, samples)| {
                let most = f64::from(level(&samples)) * 10f64.powf(-0.5) * 3f64.sqrt();
                let mut state = 1u64;
                let noisy = samples
                    .iter()
                    .map(|&sample| {
                        // The same noise every time.
                        state = state.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
                        let noise = ((state >> 33) as f64 / (1u64 << 31) as f64 * 2.0 - 1.0) * most;
                        (f64::from(sample) + noise).clamp(-32_768.0, 32_767.0) as i16
                    })
                    .collect();
                let levels: Vec<f32> = samples.chunks_exact(STEP).map(level).collect();
                let quiet = QUIET * loud(&levels);
                let without_pauses = samples.chunks_exact(STEP).zip(&levels).filter(|(_, level)| **level >= quiet).flat_map(|(step, _)| step.iter().copied()).collect();
                [(format!("{name}, as it is"), samples), (format!("{name}, with noise"), noisy), (format!("{name}, without pauses"), without_pauses)]
            })
            .collect()
    }

    /// A word without its punctuation and capitals.
    fn bare(word: &str) -> String {
        word.chars().filter(|letter| letter.is_alphanumeric()).flat_map(char::to_lowercase).collect()
    }

    /// How a joined text differs from the whole recording's around its seams.
    #[derive(Default)]
    struct Differences {
        doubled: Vec<String>,
        missing: Vec<String>,
        changed: Vec<String>,
        /// Only the punctuation or the capitals.
        marks: Vec<String>,
    }

    impl Differences {
        fn add(&mut self, more: Differences) {
            self.doubled.extend(more.doubled);
            self.missing.extend(more.missing);
            self.changed.extend(more.changed);
            self.marks.extend(more.marks);
        }

        fn none(&self) -> bool {
            self.doubled.is_empty() && self.missing.is_empty() && self.changed.is_empty() && self.marks.is_empty()
        }

        fn counts(&self) -> String {
            format!("{:>7} {:>7} {:>7} {:>7}", self.doubled.len(), self.missing.len(), self.changed.len(), self.marks.len())
        }
    }

    const COUNTED: &str = "doubled missing changed   marks";

    /// Compares two hearings within 3 s of a seam, and gives both texts there. They are laid side by side over a little
    /// more, so a word at the very end of the stretch is not taken for a difference.
    fn compared(whole: &[Word], joined: &[&Word], seam: f64) -> (Differences, String, String) {
        let near = |word: &Word, reach: f64| (word.start - seam).abs() <= reach;
        let a: Vec<&Word> = whole.iter().filter(|word| near(word, 4.5)).collect();
        let b: Vec<&Word> = joined.iter().copied().filter(|word| near(word, 4.5)).collect();
        let same = |i: usize, j: usize| bare(&a[i].w) == bare(&b[j].w);
        // How many words are the same from each pair of places to the end.
        let mut left = vec![vec![0usize; b.len() + 1]; a.len() + 1];
        for i in (0..a.len()).rev() {
            for j in (0..b.len()).rev() {
                left[i][j] = if same(i, j) { left[i + 1][j + 1] + 1 } else { left[i + 1][j].max(left[i][j + 1]) };
            }
        }
        let mut found = Differences::default();
        let (mut i, mut j) = (0, 0);
        while i < a.len() || j < b.len() {
            if i < a.len() && j < b.len() && same(i, j) {
                if a[i].w != b[j].w && near(a[i], 3.0) {
                    found.marks.push(format!("{} → {}", a[i].w, b[j].w));
                }
                (i, j) = (i + 1, j + 1);
                continue;
            }
            // All up to the next word both have.
            let (first_a, first_b) = (i, j);
            while (i < a.len() || j < b.len()) && !(i < a.len() && j < b.len() && same(i, j)) {
                if j == b.len() || (i < a.len() && left[i + 1][j] >= left[i][j + 1]) { i += 1 } else { j += 1 }
            }
            let (only_a, only_b): (Vec<&Word>, Vec<&Word>) = (a[first_a..i].iter().copied().filter(|word| near(word, 3.0)).collect(), b[first_b..j].iter().copied().filter(|word| near(word, 3.0)).collect());
            let letters = |words: &[&Word]| words.iter().map(|word| bare(&word.w)).collect::<String>();
            // One word written as two is the same words, written another way.
            let paired = if letters(&only_a) == letters(&only_b) { only_a.len().max(only_b.len()) } else { only_a.len().min(only_b.len()) };
            if paired > 0 {
                found.changed.push(format!("{} → {}", text_of(only_a.iter().copied()), text_of(only_b.iter().copied())));
            }
            found.missing.extend(only_a.iter().skip(paired).map(|word| word.w.clone()));
            found.doubled.extend(only_b.iter().skip(paired).map(|word| word.w.clone()));
        }
        let shown = |words: &[&Word]| text_of(words.iter().copied().filter(|word| near(word, 3.0)));
        let texts = (shown(&a), shown(&b));
        (found, texts.0, texts.1)
    }

    fn print(place: &str, found: &Differences, whole: &str, joined: &str) {
        println!("  {place}\n    whole:  {whole}\n    joined: {joined}");
        for (what, words) in [("doubled", &found.doubled), ("missing", &found.missing), ("changed", &found.changed), ("marks", &found.marks)] {
            if !words.is_empty() {
                println!("    {what}: {}", words.join(" | "));
            }
        }
    }

    #[test]
    fn a_doubled_a_missing_and_a_changed_word_are_told_apart() {
        let words = |text: &str| -> Vec<Word> { text.split(' ').enumerate().map(|(index, w)| Word { w: w.into(), start: index as f64 * 0.4 }).collect() };
        let told = |whole: &str, joined: &str| {
            let (whole, joined) = (words(whole), words(joined));
            let (found, ..) = compared(&whole, &joined.iter().collect::<Vec<_>>(), 1.2);
            (found.doubled, found.missing, found.changed, found.marks)
        };
        let none = Vec::<String>::new;
        assert_eq!(told("it is very, very good", "it is very, very good"), (none(), none(), none(), none()));
        assert_eq!(told("it is very good", "it is is very good").0, ["is"]);
        assert_eq!(told("it is very, very good", "it is very, good").1.len(), 1);
        assert_eq!(told("the download stopped because", "the download stopped. Because"), (none(), none(), none(), vec!["stopped → stopped.".to_string(), "because → Because".to_string()]));
        assert_eq!(told("the processor is hot", "the projects is hot"), (none(), none(), vec!["processor → projects".to_string()], none()));
        assert_eq!(told("ask Uni Matrix now", "ask UniMatrix now"), (none(), none(), vec!["Uni Matrix → UniMatrix".to_string()], none()));
    }

    #[test]
    #[ignore = "needs unimatrix-speech, the model and recordings"]
    fn real_words_with_times_read_as_the_plain_text() {
        let mut program = Program::start();
        for (name, samples) in recordings(120.0) {
            let (plain, timed) = (program.plain(&samples), program.timed(&samples));
            println!("{name}, {:.1} s:\n  plain: {plain}\n  words: {}", in_seconds(samples.len()), text_of(&timed.words));
            assert_eq!(timed.text.trim(), plain, "{name}: the text with times");
            assert_eq!(text_of(&timed.words), plain, "{name}: the words one after another");
            assert!(timed.words.windows(2).all(|pair| pair[0].start <= pair[1].start), "{name}: the words are in order");
        }
    }

    #[test]
    #[ignore = "needs unimatrix-speech, the model and recordings"]
    fn real_pieces_read_as_the_whole_recording() {
        const POINTS: usize = 24;
        let mut program = Program::start();
        let mut table = Vec::new();
        let mut bad = 0;
        for (name, samples) in ways(recordings(120.0)) {
            let levels: Vec<f32> = samples.chunks_exact(STEP).map(level).collect();
            // From where a piece before and one after both have something to be heard in.
            let (first, last) = (in_samples(CUTS.overlap + 2.0), samples.len().saturating_sub(in_samples(2.0)));
            if first + in_samples(1.0) > last {
                println!("{name}: {:.1} s are too short to be cut", in_seconds(samples.len()));
                continue;
            }
            let whole = program.timed(&samples).words;
            println!("{name}, {:.1} s:\n  {}", in_seconds(samples.len()), text_of(&whole));
            let mut all = Differences::default();
            for point in 0..POINTS {
                let anywhere = first + (last - first) * point / (POINTS - 1);
                // Every other one at the quietest moment near it, and the rest wherever they fall.
                let (at, how) = if point % 2 == 0 {
                    let step = anywhere / STEP;
                    (lull(&levels, step.saturating_sub(15).max(first / STEP)..(step + 15).min(levels.len())), "at a pause")
                } else {
                    (anywhere, "at any moment")
                };
                let start = (at / STEP).saturating_sub(in_steps(CUTS.overlap));
                let next = lull(&levels, start.saturating_sub(START_WITHIN)..start);
                let reach = in_samples(CUTS.least + CUTS.overlap);
                let pieces = [at.saturating_sub(reach)..at, next..(next + reach).min(samples.len())].map(|range| program.piece(&samples, &range));
                let seam = seam(&pieces[0], &pieces[1], CUTS.edge);
                let (found, before, after) = compared(&whole, &joined(&pieces, CUTS.edge), seam);
                if !found.none() {
                    print(&format!("cut {how}, {:.2} s, seam at {seam:.2} s", in_seconds(at)), &found, &before, &after);
                }
                all.add(found);
            }
            bad += all.doubled.len() + all.missing.len();
            table.push(format!("{} {POINTS:>5}  {name}", all.counts()));
        }
        println!("\n{COUNTED}  cuts  recording\n{}", table.join("\n"));
        assert_eq!(bad, 0, "words doubled or missing where pieces meet");
    }

    /// The pieces a recording is cut into while its machine keeps up, each with when it was cut, in samples.
    fn cut_up(samples: &[i16], cuts: Cuts) -> Vec<(Range<usize>, usize)> {
        let mut sound = Sound::default();
        sound.add(samples);
        let levels = &sound.levels;
        let (mut from, mut last) = (0, 0);
        let mut pieces = Vec::new();
        while let Some(cut) = cuts.next(levels, from, last) {
            // The least of it that was enough for this cut.
            let (mut known, mut enough) = (last / STEP, levels.len());
            while known < enough {
                let middle = (known + enough) / 2;
                if cuts.next(&levels[..middle], from, last).is_some() { enough = middle } else { known = middle + 1 }
            }
            pieces.push((from..cut.at, known * STEP));
            (from, last) = (cut.next, cut.at);
        }
        pieces.push((from..samples.len(), samples.len()));
        pieces
    }

    #[test]
    fn a_recording_is_cut_up_as_it_would_have_been_while_it_was_recorded() {
        let samples = sound(40.0, 8_000, &[(17.0..17.8, 100)]);
        assert_eq!(cut_up(&samples, CUTS)[0], (0..in_samples(17.25), in_samples(17.5)));
        assert_eq!(cut_up(&samples, CUTS).last().unwrap().0.end, samples.len());
    }

    #[test]
    #[ignore = "needs unimatrix-speech, the model and recordings; up to ten minutes"]
    fn real_best_cuts() {
        const MOST: Duration = Duration::from_secs(600);
        let mut settings = Vec::new();
        for least in [10.0, 15.0, 20.0] {
            for overlap in [3.0, 4.0, 6.0] {
                for pause in [0.3, 0.5, 0.8] {
                    settings.push((Cuts { least, overlap, pause, ..CUTS }, Differences::default(), 0usize));
                }
            }
        }
        let started = Instant::now();
        let mut program = Program::start();
        let mut counted = 0;
        // The longest first, and a minute of each, so the time is spent on as many as there are.
        let mut recordings = recordings(60.0);
        recordings.sort_by_key(|(_, samples)| std::cmp::Reverse(samples.len()));
        for (name, samples) in ways(recordings) {
            let whole = program.timed(&samples).words;
            // Many settings cut out the same piece, which is heard once.
            let mut kept: HashMap<Range<usize>, Vec<Word>> = HashMap::new();
            let mut round = Vec::new();
            for (cuts, ..) in &settings {
                let mut pieces = Vec::new();
                for (range, _) in cut_up(&samples, *cuts) {
                    if started.elapsed() > MOST {
                        break;
                    }
                    let words = kept.entry(range.clone()).or_insert_with(|| program.timed(&samples[range.clone()]).words).clone();
                    pieces.push(Piece::new(&range, words));
                }
                let mut found = Differences::default();
                for pair in pieces.windows(2) {
                    let seam = seam(&pair[0], &pair[1], cuts.edge);
                    let (more, before, after) = compared(&whole, &joined(pair, cuts.edge), seam);
                    if !more.doubled.is_empty() || !more.missing.is_empty() {
                        print(&format!("{name}: {cuts:?}, seam at {seam:.2} s"), &more, &before, &after);
                    }
                    found.add(more);
                }
                round.push((found, pieces.len().saturating_sub(1)));
            }
            if started.elapsed() > MOST {
                println!("{name}: left out, the ten minutes were over");
                break;
            }
            println!("{name}: {} pieces heard for {} settings, {:.0} s so far", kept.len(), settings.len(), started.elapsed().as_secs_f64());
            for ((_, all, seams), (found, more)) in settings.iter_mut().zip(round) {
                all.add(found);
                *seams += more;
            }
            counted += 1;
        }
        println!("\n{counted} recordings\nleast overlap pause seams {COUNTED}");
        for (cuts, all, seams) in &settings {
            println!("{:>5} {:>7} {:>5} {seams:>5} {}{}", cuts.least, cuts.overlap, cuts.pause, all.counts(), if *cuts == CUTS { "  in the code" } else { "" });
        }
        assert!(counted > 0, "not one recording was heard with every setting");
    }

    #[test]
    #[ignore = "needs unimatrix-speech, the model and recordings"]
    fn real_wait_after_the_stop() {
        let mut program = Program::start();
        for (name, samples) in recordings(120.0) {
            let asked = Instant::now();
            program.plain(&samples);
            let whole = asked.elapsed().as_secs_f64();
            let pieces = cut_up(&samples, CUTS);
            // Each piece is heard once it was cut and the one before it was heard. The last is there at the stop.
            let mut free = 0.0f64;
            for (range, known) in &pieces {
                let asked = Instant::now();
                program.timed(&samples[range.clone()]);
                free = free.max(in_seconds(*known)) + asked.elapsed().as_secs_f64();
            }
            let stop = in_seconds(samples.len());
            // Never cut, it goes whole.
            let wait = if pieces.len() == 1 { whole } else { free - stop };
            println!("{name}: {stop:.1} s in {} pieces: {whole:.2} s after the stop heard whole, {wait:.2} s in pieces", pieces.len());
        }
    }
}
