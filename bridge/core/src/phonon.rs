//! Phonon 40M Multilingual by Gradium (`ptts` 0.7.1), running in the Bridge Service's own process.
//!
//! Builds on Pocket TTS and the Mimi codec by Kyutai. The `ptts` runtime and voices are
//! MIT/Apache 2.0; Phonon 40M Multilingual weights are CC BY-NC 4.0 and fetched from UniMatrix's
//! CDN (`unimatrix-cdn.hypercoherence.com`) with Hugging Face as fallback.

use crate::speaker::{
    part_path, remove_retired_revisions, write_atomically, BoxFuture, DownloadFile, Fetcher, SpeakError, SpeakRequest, Spoken,
    VoiceEngine, VoiceModel, ANNOUNCER, COULD_NOT,
};
use std::{
    path::{Path, PathBuf},
    sync::{mpsc, Arc, Mutex},
    time::Duration,
};
use tokio::sync::oneshot;

/// Repository and pinned revision of Phonon 40M Multilingual (`en`, `fr`, `de`, `pt`, `es`).
const REPO: &str = "gradium/phonon-40m-multilingual";
const REVISION: &str = "6cd789ef4d045ecaaf164e8c49483f90f7346c48";

/// Model files shared by both quantizations, with their SHA-256 and byte sizes.
const SHARED_FILES: [(&str, &str, u64); 3] = [
    ("config.json", "e312ab694d5ec1f79ccea520a2eeec989969ce07e9b4189ae7e9ad8e035ef82e", 4_674),
    ("tokenizer.json", "a5e8c6060bf927ed367314f21355148fdf4acff6fadb94e49c86bc7182449433", 277_749),
    ("default-voice.safetensors", "dc537478eaadc1a5257fcda2e3501ab81e14c111a5d95a5838f350db2afd0f1a", 256_136),
];

/// Quantization of Phonon 40M Multilingual: 4-bit (`q4k`, 60 MB) by default, or 8-bit (`q8`, 75 MB)
/// when the user picks higher precision in Bridge Settings.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum VoiceQuality {
    #[default]
    Q4k,
    Q8,
}

impl VoiceQuality {
    pub fn as_str(self) -> &'static str {
        match self {
            VoiceQuality::Q4k => "q4k",
            VoiceQuality::Q8 => "q8",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "q4k" | "4bit" | "4-bit" => Some(VoiceQuality::Q4k),
            "q8" | "q80" | "8bit" | "8-bit" => Some(VoiceQuality::Q8),
            _ => None,
        }
    }

    pub(crate) fn other(self) -> Self {
        match self {
            VoiceQuality::Q4k => VoiceQuality::Q8,
            VoiceQuality::Q8 => VoiceQuality::Q4k,
        }
    }

    pub(crate) fn weight_file(self) -> (&'static str, &'static str, u64) {
        match self {
            VoiceQuality::Q4k => ("model.q4k.gguf", "e747dba85aad8ab0e2bd8b04cf32815e0b110a90e95353dcdfa9c1817fb2adce", 60_397_792),
            VoiceQuality::Q8 => ("model.q8.gguf", "96fa067813244e0c6c5997b98ec2596b65ec8574b14916b48e97db056ff97e27", 74_553_568),
        }
    }

    fn quant(self) -> ptts::synth::Quant {
        match self {
            VoiceQuality::Q4k => ptts::synth::Quant::Q4k,
            VoiceQuality::Q8 => ptts::synth::Quant::Q80,
        }
    }

    pub(crate) fn files(self) -> [(&'static str, &'static str, u64); 4] {
        [SHARED_FILES[0], SHARED_FILES[1], SHARED_FILES[2], self.weight_file()]
    }
}

/// Maps a UniMatrix spoken language code (`en`, `de`, `fr`, `es`, `pt`) to `ptts`'s normalizer language.
pub(crate) fn parse_lang(code: &str) -> Option<ptts::preprocess::Lang> {
    use ptts::preprocess::Lang;
    match code.trim().to_ascii_lowercase().as_str() {
        "en" => Some(Lang::En),
        "de" => Some(Lang::De),
        "fr" => Some(Lang::Fr),
        "es" => Some(Lang::Es),
        "pt" => Some(Lang::Pt),
        _ => None,
    }
}

/// The voice a speaker's name is said in, so a new agent is heard at once: Hadley from Gradium's
/// catalog (Apache 2.0), at the revision `ptts` names.
const VOICES_REPO: &str = "gradium/phonon-voices";
const VOICES_REVISION: &str = "da6c9ec0d47be8df5c87c730a3aa97187f3229c3";
const ANNOUNCER_FILE: (&str, &str, u64) =
    ("voices/bXwrkHhURL1VFJdG.safetensors", "a879938aa9a2df0a8220bdadef88137929f71e887bd91e7db205bd5fa11661d2", 256_136);

/// The voices an agent may speak in besides the default one, from the same catalog, fetched the first
/// time an agent needs one.
const VOICES: [(&str, &str, &str, u64); 7] = [
    ("miles", "voices/d9XCyhjo4JhkHF1d.safetensors", "eab20e4f159b48cfbc01b1885804e24f681f80e7a64f909182763a4e3361bee8", 256_136),
    ("hugh", "voices/YyKcxPG7iIgS3jsK.safetensors", "3169d74b47a54d1eb15e4c243f56393abe9fe90c7e1c308ecf96ee67618b152a", 256_136),
    ("edwin", "voices/zUCxzrOrugTSis03.safetensors", "ff1d0735b8b45710462b1d1f846da040f970c6eb62c7c2f36dbfb8e5bde74f1e", 256_136),
    ("maeve", "voices/6PWnV0Nq4wu7RVBT.safetensors", "56494ee67d533ad227ff0dfd0b1c13ff5aa91f1ad6e596e66c2986ba3005e844", 256_136),
    ("bryony", "voices/gfP44RlHwr2kEwk7.safetensors", "bcc207a73b7885e45b49ab633d3377a10158292e3a7cef9cd6764ad107f1cb9b", 256_136),
    ("delia", "voices/nGzMHMPAWGaJFHOo.safetensors", "a0c3dcb91b2247eca56536be9ae8e8becc1c807b1136c5fe101552d6a155b24a", 256_136),
    ("pippa", "voices/uem82D50GRv2Dwma.safetensors", "d41a8f01d6e33450f1ce062d332914da10beee99e585dab531750706f187c48a", 256_136),
];

/// Native speaker embeddings for non-English languages (`de`, `fr`, `es`, `pt`) from the same pinned
/// `gradium/phonon-voices` catalog (Apache 2.0).
const LOCALIZED_VOICES: [(&str, &str, &str, u64); 32] = [
    // German (de-de): Henrik, Leon, Mika, Anton / Nele, Annika, Josefine, Svea
    ("default-de", "voices/yyS1KYWs6mXoEw7D.safetensors", "4a1bea252ee32f44dff1852894a521bb5de0b58a3ba5f18011c84aab0ad45916", 256_136),
    ("miles-de", "voices/20zdyYrQPzKlCwkk.safetensors", "28af62a4ed8af73b560dd5f78f48045969a74306f2d85aedcb4c820025f74870", 256_136),
    ("hugh-de", "voices/R3uU1GTAZJotUhUs.safetensors", "36840305b88f217cc20e153276eaaf74718e5e2b50ac05f0dd6c4606b0d576a2", 256_136),
    ("edwin-de", "voices/3ZKKapPOvuWFcw9f.safetensors", "b645c79148a02f6cd2ef7a6b3658373166e19a9a1c49fb81408be5d79667e6cb", 256_136),
    ("maeve-de", "voices/2A2fFf8SkDEJ8nzx.safetensors", "5d5ad59fdd4642cd162f082873b27f658705a5d8598957d6274b30bf4bd4dc0b", 256_136),
    ("bryony-de", "voices/p6Uutkyi3j2iNAUu.safetensors", "0a4ec738c4222645f175dca1015686b0a628f100650a5e0ab26e88d0a9b60fd4", 256_136),
    ("delia-de", "voices/yadpmqsHVrYC0NJp.safetensors", "f0c5e9b03ec651da1b8ae2d76f23b46381c9943e1e7c7ad434f66a6bb1a16d44", 256_136),
    ("pippa-de", "voices/Adoh4wA9tp5QXJi9.safetensors", "0179a71e0aa1e89320ed35da4c6dea30384f98d24ee931517916742ccf7e6002", 256_136),
    // French (fr-fr): Arnaud, Lucien, Marius, Jules / Hélène, Tiphaine, Ninon, Orianne
    ("default-fr", "voices/aXMVwiUhITMrwPzd.safetensors", "22421f1fbb25d325eabc351500fed2e92c53b54facc4bc97ba3bc6cc6e75e42c", 256_136),
    ("miles-fr", "voices/LIv4NaG8ay4Mhqtd.safetensors", "4f7f904c976c0b493e9d42654dc81d4f9e686b986fbb3a7d511a7dcc41c7dea6", 256_136),
    ("hugh-fr", "voices/biuhvu17TxVKOcyy.safetensors", "a859356200a33faf75c591d24fc0fbb998aa66b53c2120f392ef6305d824ec9d", 256_136),
    ("edwin-fr", "voices/YKeBw3OV1RgpdhLh.safetensors", "16c1df0d46be869159d4a40c81b888eaa8dbc494045e57b24d293384149f008e", 256_136),
    ("maeve-fr", "voices/Vvakv7iWZCUrBooR.safetensors", "a8c97074fdb4044fc8da2873bdccd8b2a64beeedab859d241d5fc11c0c400aad", 256_136),
    ("bryony-fr", "voices/0fvH6XAKvA748v2v.safetensors", "5646677e9cf4a517e8cc316f94a34e18fa987e224925d916d6fe13396579b95b", 256_136),
    ("delia-fr", "voices/qtPlUYAZ4EJDuWMm.safetensors", "250af13c97fdc3519ccde9c8d5e1ae1953f8ad365fc7d736aa5eae2ad2e14473", 256_136),
    ("pippa-fr", "voices/TUk4X11S6UytB3G6.safetensors", "cae40431c178258727313c8c4f7c037645ece7fc2f4287644cc7a7138ca4e90c", 256_136),
    // Spanish (es-es & es-mx): Guillermo, Ulises, Iker, Leonel / Alicia, Azucena, Nerea, Regina
    ("default-es", "voices/FaLVVqpFQcDOtq45.safetensors", "31a3837cc6705f37f95c27282ebeba71609b32204622245a6436258cd3d3497d", 256_136),
    ("miles-es", "voices/G5HLUsQd659UtRe7.safetensors", "fba1a4349c3c86aabc58d6570a82fac0ed643e5e7aa97b52a3ede6b792e6d420", 256_136),
    ("hugh-es", "voices/t-_TS1e-0GzDAX02.safetensors", "25c6df91a261bcb96d9e5152c9b0988398859c0e6f4ee5f08dd577fd3bd0300d", 256_136),
    ("edwin-es", "voices/BkuASiOJRrJEB5qA.safetensors", "d32ad93e71b8c726a8f1aac62f276db82346fc1a74a02cfc18ce2b867cf20a07", 256_136),
    ("maeve-es", "voices/4701YgRXjkBcg6sL.safetensors", "74c6bf732b76478e77072d21feca13b0bf0c664eccd2186902a63ba0d9effe59", 256_136),
    ("bryony-es", "voices/KJpIQlbYrZPA4aLq.safetensors", "b5bcbbce39a6332b2f79067be19688753c28c1fc4053bf41fd4608d54c24e1ee", 256_136),
    ("delia-es", "voices/EQcQFGkYfMn5YJgx.safetensors", "c419a49606182c98e06c369d0cfb9b66cc0f16bfdbc70490fa7daf2289144986", 256_136),
    ("pippa-es", "voices/s58clrg2fe0MO7Y-.safetensors", "ab923d4fd9ed09954e3a91c61780bcd536f5bb5787e1d0541cb6ff56dd7ff531", 256_136),
    // Portuguese (pt-br): Otávio, Marcelo, Vitor, Davi / Clarice, Débora, Flávia, Rafaela
    ("default-pt", "voices/JYtmeaysoaR0Wybf.safetensors", "2450c247061a20c202f63caabe4594379a8fc8599f9fcbb28642a2dd3d247ad1", 256_136),
    ("miles-pt", "voices/qDeAnE4L4bk0BRz1.safetensors", "842930df459e1d636cdd3414cd60ab2631ebfdff29460a922415e506b1cc5ed1", 256_136),
    ("hugh-pt", "voices/mWgyMRkFED70QxQv.safetensors", "8732e9ed54a3380cf864152d3adfd0ed056af85f5e2f468395244a51a923842e", 256_136),
    ("edwin-pt", "voices/NuUr_x5V90hSHzCJ.safetensors", "593c8c56619008116b30d7ad1bae5433d6834060b5b757e51799574601badd99", 256_136),
    ("maeve-pt", "voices/sGCMzFIA53ppIngM.safetensors", "edbfd1498e78dab5a1f707c4ff5a169e887741abf4e78d2e9759d242cd32b25c", 256_136),
    ("bryony-pt", "voices/K8mj96kYHMy8q3Hb.safetensors", "00d4323db427bb68d8b6eed15b1294840e2037bcabc1d6fe6385191efae414b0", 256_136),
    ("delia-pt", "voices/gOc90Rjmv5CobHCj.safetensors", "f6e911481dd0bd60a36d77c1883f2f237b5b78275615498764a07456e8685c7c", 256_136),
    ("pippa-pt", "voices/6k6cRt7QJfm5ChrH.safetensors", "96ca40ceb24b3cbbff9868c6a920f6c7ff3d471b76698d8cd8b7c542c38d814f", 256_136),
];

/// Resolves an App's voice slot (`None` for default, `"miles"`..`"pippa"`, or `"announcer"`) and
/// spoken language (`"en"`, `"de"`, `"fr"`, `"es"`, `"pt"`) to the Phonon catalog voice key.
pub(crate) fn resolve_voice(slot: Option<&str>, lang: Option<&str>) -> Option<String> {
    if slot == Some(ANNOUNCER) {
        return Some(ANNOUNCER.to_string());
    }
    let normalized_slot = slot.map(str::trim).filter(|name| !name.is_empty());
    let code = lang.and_then(unimatrix_protocol::spoken_lang).unwrap_or("en");
    if code == "en" {
        return normalized_slot.filter(|name| *name != "default").map(str::to_string);
    }
    let base = normalized_slot.unwrap_or("default");
    let localized = format!("{base}-{code}");
    if voice_file(&localized).is_some() {
        Some(localized)
    } else {
        normalized_slot.filter(|name| *name != "default").map(str::to_string)
    }
}

/// A Phonon voice's file in the catalog, its SHA-256 and size, by its name here.
pub(crate) fn voice_file(name: &str) -> Option<(&'static str, &'static str, u64)> {
    if name == ANNOUNCER {
        return Some(ANNOUNCER_FILE);
    }
    VOICES
        .iter()
        .chain(LOCALIZED_VOICES.iter())
        .find(|(known, ..)| *known == name)
        .map(|(_, file, sha256, size)| (*file, *sha256, *size))
}

enum Job {
    Warm,
    Speak {
        text: String,
        voice: Option<String>,
        lang: ptts::preprocess::Lang,
        reply: oneshot::Sender<Result<Spoken, String>>,
    },
}

pub(crate) struct Phonon {
    root: Mutex<PathBuf>,
    quality: Mutex<VoiceQuality>,
    /// Dropping the sender lets any in-flight `Job::Speak` finish before the worker thread exits.
    jobs: Mutex<Option<mpsc::Sender<Job>>>,
}

impl Phonon {
    pub(crate) fn new(root: PathBuf) -> Self {
        Self { root: Mutex::new(root), quality: Mutex::default(), jobs: Mutex::default() }
    }

    pub(crate) fn quality(&self) -> VoiceQuality {
        *self.quality.lock().expect("quality lock")
    }

    /// Picks another quantization. Releases `quality` before locking `jobs` so lock order never inverts.
    pub(crate) fn set_quality(&self, quality: VoiceQuality) {
        let changed = {
            let mut current = self.quality.lock().expect("quality lock");
            if *current != quality {
                *current = quality;
                true
            } else {
                false
            }
        };
        if changed {
            *self.jobs.lock().expect("jobs lock") = None;
        }
    }

    fn dir(&self) -> PathBuf {
        self.root.lock().expect("root lock").join("phonon").join(REVISION)
    }

    pub(crate) fn voice_path(&self, name: &str) -> PathBuf {
        self.dir().join("voices").join(format!("{name}.safetensors"))
    }

    /// Removes older Phonon revision folders (such as Phonon 31M after upgrading).
    pub(crate) fn remove_retired_revisions(&self) {
        remove_retired_revisions(&self.folder(), REVISION);
    }

    /// Removes the unselected quantization's weight file (and any `.part`) once the chosen one is ready.
    pub(crate) fn remove_unused_weights(&self) {
        let dir = self.dir();
        let (unused, _, _) = self.quality().other().weight_file();
        let weight = dir.join(unused);
        for path in [weight.clone(), weight.with_extension("part"), part_path(&weight)] {
            if let Err(error) = std::fs::remove_file(&path) {
                if error.kind() != std::io::ErrorKind::NotFound {
                    tracing::warn!("could not delete unused voice weights {}: {error}", path.display());
                }
            }
        }
    }

    /// Fetches a Phonon catalog voice unless it is already here. Without it the default voice speaks.
    pub(crate) async fn fetch_voice(&self, voice: &str, fetcher: &Fetcher) -> Result<(), String> {
        let Some((name, sha256, size)) = voice_file(voice) else { return Err(format!("there is no voice {voice}")) };
        let path = self.voice_path(voice);
        if std::fs::metadata(&path).is_ok_and(|meta| meta.len() == size) || !self.ready() {
            return Ok(());
        }
        let relpath = format!("{VOICES_REPO}/resolve/{VOICES_REVISION}/{name}");
        let bytes = fetcher.fetch_verified(&relpath, sha256, size, Duration::from_secs(120), |_| {}).await?;
        write_atomically(&path, &bytes).map_err(|error| {
            tracing::warn!("could not save Phonon voice {}: {error}", path.display());
            "The voice file could not be saved.".to_string()
        })
    }

    fn send(&self, job: Job) -> Result<(), SpeakError> {
        if !self.ready() {
            return Err(SpeakError::Failed("Voice messages are switched off on this machine.".to_string()));
        }
        // Snapshot `dir` and `quality` before locking `jobs` so `quality` and `jobs` are never nested.
        let dir = self.dir();
        let quality = self.quality();
        let mut jobs = self.jobs.lock().expect("jobs lock");
        if jobs.is_none() {
            let (sender, receiver) = mpsc::channel();
            std::thread::Builder::new()
                .name("voice-phonon".into())
                .spawn(move || speak_forever(&dir, quality, receiver))
                .map_err(|error| {
                    tracing::warn!("could not start Phonon worker thread: {error}");
                    SpeakError::Failed(COULD_NOT.to_string())
                })?;
            *jobs = Some(sender);
        }
        if let Err(mpsc::SendError(job)) = jobs.as_ref().expect("just started").send(job) {
            *jobs = None;
            drop(jobs);
            return self.send(job);
        }
        Ok(())
    }
}

impl VoiceEngine for Phonon {
    fn id(&self) -> VoiceModel {
        VoiceModel::Phonon
    }

    fn supports_custom_voices(&self) -> bool {
        false
    }

    fn set_root(&self, root: &Path) {
        *self.root.lock().expect("root lock") = root.to_path_buf();
        *self.jobs.lock().expect("jobs lock") = None;
    }

    fn files(&self) -> Vec<DownloadFile> {
        let dir = self.dir();
        self.quality()
            .files()
            .into_iter()
            .map(|(name, sha256, size)| DownloadFile {
                relpath: format!("{REPO}/resolve/{REVISION}/{name}"),
                local_path: dir.join(name),
                sha256,
                size,
            })
            .collect()
    }

    fn folder(&self) -> PathBuf {
        self.root.lock().expect("root lock").join("phonon")
    }

    fn names_dir(&self) -> PathBuf {
        self.dir().join("names")
    }

    fn ready(&self) -> bool {
        let dir = self.dir();
        self.quality()
            .files()
            .iter()
            .all(|(name, _, size)| std::fs::metadata(dir.join(name)).is_ok_and(|meta| meta.len() == *size))
    }

    fn install_error(&self) -> Option<String> {
        None
    }

    fn start_error(&self) -> Option<String> {
        None
    }

    fn clear_start_error(&self) {}

    fn set_on_change(&self, _on_change: Arc<dyn Fn() + Send + Sync>) {}

    fn cleanup_after_download(&self) {
        self.remove_retired_revisions();
        self.remove_unused_weights();
    }

    fn after_download<'a>(&'a self, fetcher: &'a Fetcher) -> BoxFuture<'a, Result<(), String>> {
        Box::pin(async move {
            // Without the announcer, names are still said in the default voice.
            if let Err(error) = self.fetch_voice(ANNOUNCER, fetcher).await {
                tracing::warn!("Phonon announcer voice could not be fetched: {error}");
            }
            Ok(())
        })
    }

    fn warm(&self) {
        let _ = self.send(Job::Warm);
    }

    fn speak<'a>(&'a self, req: SpeakRequest, fetcher: &'a Fetcher) -> BoxFuture<'a, Result<Spoken, SpeakError>> {
        Box::pin(async move {
            let parsed_lang =
                parse_lang(&req.lang).ok_or_else(|| SpeakError::Failed(format!("Unsupported language: {}", req.lang)))?;
            let voice = resolve_voice(req.slot.as_deref(), Some(&req.lang));
            if let Some(name) = voice.as_deref() {
                if let Err(error) = self.fetch_voice(name, fetcher).await {
                    tracing::warn!("the voice {name} could not be fetched: {error}");
                }
            }
            let (reply, spoken) = oneshot::channel();
            self.send(Job::Speak { text: req.text, voice, lang: parsed_lang, reply })?;
            spoken
                .await
                .map_err(|_| SpeakError::Failed("The voice stopped. Try again.".to_string()))?
                .map_err(SpeakError::Failed)
        })
    }

    fn stop(&self) {
        *self.jobs.lock().expect("jobs lock") = None;
    }

    fn stopped<'a>(&'a self) -> BoxFuture<'a, ()> {
        Box::pin(async move {
            self.stop();
        })
    }
}

fn speak_forever(dir: &Path, quality: VoiceQuality, jobs: mpsc::Receiver<Job>) {
    use ptts::{
        checkpoint::{Checkpoint, ResolveOptions},
        preprocess::{normalize_text, Normalize, Rules},
        synth::{DeviceKind, SpeechOptions},
    };
    let started = std::time::Instant::now();
    let (weights, _, _) = quality.weight_file();
    let loaded = Checkpoint::resolve(dir, ResolveOptions { quant: quality.quant(), weights: Some(weights) }).and_then(|checkpoint| {
        let mut tts = checkpoint.builder(Normalize::OFF).device(DeviceKind::Cpu).build()?;
        checkpoint.register_voices(&mut tts);
        Ok(tts)
    });
    let mut tts = match loaded {
        Ok(tts) => tts,
        Err(error) => {
            tracing::warn!("Phonon 40M could not be loaded: {error}");
            for job in jobs.try_iter() {
                if let Job::Speak { reply, .. } = job {
                    let _ = reply.send(Err("Phonon 40M could not be loaded.".to_string()));
                }
            }
            return;
        }
    };
    let rate = tts.sample_rate() as u32;
    if let Ok(stream) = tts.stream("Ready.") {
        for _ in stream {}
    }
    tracing::info!(ms = started.elapsed().as_millis() as u64, quality = quality.as_str(), "Phonon 40M is loaded");
    for job in jobs {
        let Job::Speak { text, voice, lang, reply } = job else { continue };
        let normalized = normalize_text(&text, lang, Rules::DEFAULT);
        let voice = voice.filter(|name| {
            if tts.voices().contains(name) {
                return true;
            }
            let path = dir.join("voices").join(format!("{name}.safetensors"));
            path.is_file() && tts.add_voice_file(name, &path).is_ok()
        });
        let made = match &voice {
            Some(name) => tts.say_with(&normalized, &SpeechOptions::default().voice(name.clone())),
            None => tts.say(&normalized),
        };
        let result = match made {
            Ok(samples) => Ok(Spoken { rate, samples, voice: voice.unwrap_or_else(|| "default".into()) }),
            Err(error) => {
                tracing::warn!("Phonon 40M could not speak a sentence: {error}");
                Err(COULD_NOT.to_string())
            }
        };
        let _ = reply.send(result);
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::{
        speaker::{is_known_voice_slot, Speaker},
        voices::VoiceStore,
    };

    pub(crate) fn pretend_downloaded_quality(root: &Path, quality: VoiceQuality) {
        let dir = root.join("phonon").join(REVISION);
        std::fs::create_dir_all(&dir).unwrap();
        for (name, _, size) in quality.files() {
            std::fs::File::create(dir.join(name)).unwrap().set_len(size).unwrap();
        }
    }

    pub(crate) fn pretend_announcer(root: &Path) {
        let path = root.join("phonon").join(REVISION).join("voices").join(format!("{ANNOUNCER}.safetensors"));
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::File::create(path).unwrap().set_len(ANNOUNCER_FILE.2).unwrap();
    }

    #[test]
    fn voice_quality_and_languages_parse_cleanly() {
        assert_eq!(VoiceQuality::default(), VoiceQuality::Q4k);
        assert_eq!(VoiceQuality::parse("q4k"), Some(VoiceQuality::Q4k));
        assert_eq!(VoiceQuality::parse("4-bit"), Some(VoiceQuality::Q4k));
        assert_eq!(VoiceQuality::parse("q8"), Some(VoiceQuality::Q8));
        assert_eq!(VoiceQuality::parse("8-bit"), Some(VoiceQuality::Q8));
        assert_eq!(VoiceQuality::parse("q16"), None);
        assert_ne!(VoiceQuality::Q4k.weight_file().0, VoiceQuality::Q8.weight_file().0);

        for code in ["en", "de", "fr", "es", "pt"] {
            assert!(parse_lang(code).is_some(), "{code}");
        }
        assert!(parse_lang("it").is_none());
    }

    #[test]
    fn the_agents_voices_are_pinned_and_apart_from_the_announcers() {
        assert_eq!(voice_file(ANNOUNCER), Some(ANNOUNCER_FILE));
        assert_eq!(voice_file("default"), None, "the default English voice comes with the model");
        assert_eq!(voice_file("hadley"), None);
        assert!(is_known_voice_slot(ANNOUNCER));
        assert!(is_known_voice_slot("miles"));
        assert!(!is_known_voice_slot("default"));
        assert!(!is_known_voice_slot("miles-de"));
        let mut files: Vec<&str> = VOICES
            .iter()
            .chain(LOCALIZED_VOICES.iter())
            .map(|(_, file, ..)| *file)
            .chain([ANNOUNCER_FILE.0])
            .collect();
        files.sort();
        files.dedup();
        assert_eq!(files.len(), VOICES.len() + LOCALIZED_VOICES.len() + 1, "each voice is its own file");
        for (name, file, sha256, size) in VOICES.iter().chain(LOCALIZED_VOICES.iter()).copied() {
            assert_eq!(voice_file(name), Some((file, sha256, size)));
            assert!(file.starts_with("voices/") && file.ends_with(".safetensors") && sha256.len() == 64 && size == 256_136, "{name}");
            assert!(name.chars().all(|c| c.is_ascii_lowercase() || c == '-'), "{name} is a plain file name");
        }
    }

    #[test]
    fn voice_resolution_maps_every_slot_to_native_voices_per_language() {
        for lang in [None, Some("en"), Some("de"), Some("fr"), Some("es"), Some("pt")] {
            assert_eq!(resolve_voice(Some(ANNOUNCER), lang).as_deref(), Some(ANNOUNCER));
        }
        assert_eq!(resolve_voice(None, None), None);
        assert_eq!(resolve_voice(None, Some("en")), None);
        assert_eq!(resolve_voice(Some("default"), Some("en")), None);
        for (slot, ..) in VOICES {
            assert_eq!(resolve_voice(Some(slot), Some("en")).as_deref(), Some(slot));
        }
        for lang in ["de", "fr", "es", "pt"] {
            let def = resolve_voice(None, Some(lang)).expect("default resolves to native voice");
            assert_eq!(def, format!("default-{lang}"));
            assert!(voice_file(&def).is_some(), "{def}");
            assert_eq!(resolve_voice(Some("default"), Some(lang)).as_deref(), Some(def.as_str()));
            for (slot, ..) in VOICES {
                let localized = resolve_voice(Some(slot), Some(lang)).expect("slot resolves to native voice");
                assert_eq!(localized, format!("{slot}-{lang}"));
                assert!(voice_file(&localized).is_some(), "{localized}");
            }
        }
    }

    #[tokio::test]
    async fn a_phonon_voice_is_fetched_only_once_the_model_is_here() {
        let dir = tempfile::tempdir().unwrap();
        let phonon = Phonon::new(dir.path().to_path_buf());
        let fetcher = Fetcher::new();
        assert!(phonon.fetch_voice("nobody", &fetcher).await.unwrap_err().contains("no voice"));
        assert_eq!(phonon.fetch_voice("miles", &fetcher).await, Ok(()));
        assert!(!phonon.voice_path("miles").exists());
    }

    #[test]
    fn switching_quality_tracks_its_weights_and_removes_stale_revisions_and_weights() {
        let root = tempfile::tempdir().unwrap();
        let old_rev = root.path().join("phonon").join("92741c5b07d085ff840e26fea8ce43110b87852f");
        std::fs::create_dir_all(&old_rev).unwrap();
        std::fs::write(old_rev.join("model.q4k.gguf"), b"old").unwrap();

        let phonon = Phonon::new(root.path().to_path_buf());
        pretend_downloaded_quality(root.path(), VoiceQuality::Q4k);
        assert!(phonon.ready());
        phonon.remove_retired_revisions();
        assert!(!old_rev.exists(), "old 31M revision removed");

        phonon.set_quality(VoiceQuality::Q8);
        assert!(!phonon.ready(), "8-bit weights not present yet");
        pretend_downloaded_quality(root.path(), VoiceQuality::Q8);
        assert!(phonon.ready());
        phonon.remove_unused_weights();
        let dir = root.path().join("phonon").join(REVISION);
        assert!(!dir.join("model.q4k.gguf").exists(), "4-bit weights removed once 8-bit is active");
        assert!(dir.join("model.q8.gguf").exists());
    }

    /// The middle pitch of voiced speech, in Hz, by autocorrelation over 40 ms frames.
    fn pitch(pcm: &[f32], rate: f32) -> f32 {
        let frame = (rate * 0.04) as usize;
        let (low, high) = ((rate / 400.0) as usize, (rate / 70.0) as usize);
        let mut found = Vec::new();
        for chunk in pcm.chunks(frame).filter(|chunk| chunk.len() == frame) {
            let energy: f32 = chunk.iter().map(|x| x * x).sum();
            if energy / (frame as f32) < 1e-4 {
                continue;
            }
            let best = (low..high.min(frame - 1))
                .map(|lag| (lag, chunk.iter().zip(&chunk[lag..]).map(|(a, b)| a * b).sum::<f32>() / energy))
                .max_by(|a, b| a.1.total_cmp(&b.1));
            if let Some((lag, _)) = best.filter(|(_, strength)| *strength > 0.5) {
                found.push(rate / lag as f32);
            }
        }
        found.sort_by(f32::total_cmp);
        found.get(found.len() / 2).copied().unwrap_or(0.0)
    }

    fn phonon_speaker_for_test(root: &Path) -> Speaker {
        let speaker = Speaker::new(root.to_path_buf(), Arc::new(VoiceStore::new(root.join("voices"))));
        speaker.set_model(VoiceModel::Phonon);
        speaker
    }

    /// A name in the announcer's voice is clearly higher than a line in the default voice, and one
    /// asked for before its file is here is said in the default voice and says so.
    /// UNIMATRIX_PHONON names the model's folder, UNIMATRIX_ANNOUNCER the voice file.
    #[tokio::test]
    #[ignore = "needs Phonon's files"]
    async fn a_name_is_said_in_the_announcers_voice() {
        let source = PathBuf::from(std::env::var("UNIMATRIX_PHONON").expect("UNIMATRIX_PHONON"));
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("phonon").join(REVISION);
        std::fs::create_dir_all(&dir).unwrap();
        for (name, _, _) in VoiceQuality::Q4k.files() {
            std::fs::copy(source.join(name), dir.join(name)).unwrap();
        }
        let speaker = phonon_speaker_for_test(root.path());
        let heard = |spoken: Spoken| (pitch(&spoken.samples, spoken.rate as f32), spoken.voice);
        let line = "Storefront. Robin's Stories.";
        let (usual, _) = heard(speaker.speak(line.into(), None, Some("en".into())).await.unwrap());
        let (_, before) = heard(speaker.speak(line.into(), Some(ANNOUNCER.into()), Some("en".into())).await.unwrap());
        assert_eq!(before, "default");
        let announcer_path = dir.join("voices").join(format!("{ANNOUNCER}.safetensors"));
        std::fs::create_dir_all(announcer_path.parent().unwrap()).unwrap();
        std::fs::copy(std::env::var("UNIMATRIX_ANNOUNCER").expect("UNIMATRIX_ANNOUNCER"), &announcer_path).unwrap();
        let (announcer, after) = heard(speaker.speak(line.into(), Some(ANNOUNCER.into()), Some("en".into())).await.unwrap());
        assert_eq!(after, "announcer");
        println!("default {usual:.0} Hz, announcer {announcer:.0} Hz");
        assert!(announcer > usual * 1.3, "the announcer stands apart: {announcer:.0} Hz against {usual:.0} Hz");
    }

    /// Speaks with the real multilingual model in English and German (and both 4-bit and 8-bit when present),
    /// from the folder named by UNIMATRIX_PHONON.
    #[tokio::test]
    #[ignore = "needs Phonon's files"]
    async fn the_loaded_voice_speaks_one_sentence_after_another() {
        let source = PathBuf::from(std::env::var("UNIMATRIX_PHONON").expect("UNIMATRIX_PHONON"));
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("phonon").join(REVISION);
        std::fs::create_dir_all(&dir).unwrap();
        for (name, _, _) in VoiceQuality::Q4k.files() {
            std::fs::copy(source.join(name), dir.join(name)).unwrap();
        }
        let speaker = phonon_speaker_for_test(root.path());
        let loading = std::time::Instant::now();
        speaker.warm();
        let first = speaker.speak("Ready.".into(), None, Some("en".into())).await.unwrap();
        println!("loaded and warmed in {:?}", loading.elapsed());
        assert_eq!(first.rate, 24_000);
        for (lang, sentence) in [
            ("en", "Checking the cart code."),
            ("en", "The build failed on Android."),
            ("de", "Guten Morgen Robin, alle 7 Tests sind bestanden."),
        ] {
            let asked = std::time::Instant::now();
            let spoken = speaker.speak(sentence.into(), Some("miles".into()), Some(lang.into())).await.unwrap();
            let seconds = spoken.samples.len() as f32 / spoken.rate as f32;
            println!("[{lang}] {:?} for {seconds:.2} s of speech: {sentence}", asked.elapsed());
            assert!(seconds > 0.8, "{sentence}: {seconds} s");
            assert_eq!(spoken.voice, "default", "miles was not fetched, so the default voice spoke");
        }
        if source.join("model.q8.gguf").is_file() {
            std::fs::copy(source.join("model.q8.gguf"), dir.join("model.q8.gguf")).unwrap();
            speaker.set_quality(VoiceQuality::Q8);
            let spoken = speaker.speak("Alle 7 Tests sind bestanden.".into(), None, Some("de".into())).await.unwrap();
            assert_eq!(spoken.rate, 24_000);
            assert!(spoken.samples.len() as f32 / spoken.rate as f32 > 0.8);
        }
    }

    /// The App says a line in parts, cut at its natural breaks (`partsOf` in `app/ui/voice.js`). The first part has to
    /// be made sooner than the whole first sentence, which it asked for before, and a part that ends in a comma has to
    /// end there instead of the voice running on. UNIMATRIX_PHONON names the model's folder.
    #[tokio::test]
    #[ignore = "needs Phonon's files"]
    async fn a_lines_first_part_is_made_sooner_than_its_first_sentence() {
        let source = PathBuf::from(std::env::var("UNIMATRIX_PHONON").expect("UNIMATRIX_PHONON"));
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("phonon").join(REVISION);
        std::fs::create_dir_all(&dir).unwrap();
        for (name, _, _) in VoiceQuality::Q4k.files() {
            std::fs::copy(source.join(name), dir.join(name)).unwrap();
        }
        let speaker = phonon_speaker_for_test(root.path());
        // The model is loaded before anything is timed.
        speaker.speak("Ready.".into(), None, Some("en".into())).await.unwrap();
        for [sentence, first, second] in [
            [
                "I looked at the cart code — the total ignores the coupon.",
                "I looked at the cart code,",
                "the total ignores the coupon.",
            ],
            [
                "The three files are changed; the tests come right after that.",
                "The three files are changed;",
                "the tests come right after that.",
            ],
            [
                "Here is what I will do next: three files change, and each gets a test.",
                "Here is what I will do next:",
                "three files change, and each gets a test.",
            ],
            [
                "When the coupon is applied twice in the same cart, the total goes below zero and the order fails.",
                "When the coupon is applied twice in the same cart,",
                "the total goes below zero and the order fails.",
            ],
        ] {
            let mut made_in = [Vec::new(), Vec::new(), Vec::new()];
            // In turn, so whatever else the machine does meanwhile slows all three alike.
            for _ in 0..3 {
                for (text, times) in [sentence, first, second].into_iter().zip(&mut made_in) {
                    let asked = std::time::Instant::now();
                    let spoken = speaker.speak(text.into(), None, Some("en".into())).await.unwrap();
                    times.push(asked.elapsed());
                    let seconds = spoken.samples.len() as f32 / spoken.rate as f32;
                    println!("{:?} for {seconds:.2} s of speech: {text}", asked.elapsed());
                    if text.ends_with(',') {
                        let usual = 0.93 + 0.05 * text.chars().count() as f32;
                        assert!(seconds <= usual + 2.0, "the voice ran on after the comma, {seconds:.2} s against {usual:.2} s: {text}");
                    }
                }
            }
            let [before, now, next] = made_in.map(|mut times| {
                times.sort();
                times[times.len() / 2]
            });
            println!("medians: the first sentence {before:?}, the first part {now:?}, the second part {next:?}: {sentence}");
            assert!(now < before, "the first part took {now:?}, the first sentence {before:?}: {sentence}");
        }
    }

    /// Real sentences packed with Opus, as they go to an App: how small, how fast, and the voice
    /// still at its pitch when unpacked. UNIMATRIX_PHONON names the model's folder.
    #[tokio::test]
    #[ignore = "needs Phonon's files"]
    async fn a_real_sentence_packs_small_and_keeps_its_voice() {
        let source = PathBuf::from(std::env::var("UNIMATRIX_PHONON").expect("UNIMATRIX_PHONON"));
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("phonon").join(REVISION);
        std::fs::create_dir_all(&dir).unwrap();
        for (name, _, _) in VoiceQuality::Q4k.files() {
            std::fs::copy(source.join(name), dir.join(name)).unwrap();
        }
        let speaker = phonon_speaker_for_test(root.path());
        for (lang, sentence) in [
            ("en", "Checking the cart code."),
            ("en", "I'm looking at the Gradle error now, and I'll tell you what I find."),
            ("de", "Guten Morgen Robin, alle 7 Tests sind bestanden."),
        ] {
            let spoken = speaker.speak(sentence.into(), None, Some(lang.into())).await.unwrap();
            let seconds = spoken.samples.len() as f32 / spoken.rate as f32;
            let packing = std::time::Instant::now();
            let packed = unimatrix_speech_codec::pack(&spoken.samples, spoken.rate).unwrap();
            let packed_in = packing.elapsed();
            let unpacking = std::time::Instant::now();
            let heard: Vec<f32> = unimatrix_speech_codec::unpack(&packed, spoken.rate).unwrap().iter().map(|&s| s as f32 / 32768.0).collect();
            let unpacked_in = unpacking.elapsed();
            let (before, after) = (pitch(&spoken.samples, spoken.rate as f32), pitch(&heard, spoken.rate as f32));
            println!(
                "[{lang}] {seconds:.2} s: {} bytes packed from {}, {:.1} KB/s, packed in {packed_in:?}, unpacked in {unpacked_in:?}, pitch {before:.0} -> {after:.0} Hz",
                packed.len(),
                spoken.samples.len() * 2,
                packed.len() as f32 / seconds / 1000.0
            );
            assert_eq!(heard.len(), spoken.samples.len());
            assert!(packed.len() as f32 / seconds < 4_000.0, "{} bytes for {seconds} s", packed.len());
            assert!((after / before - 1.0).abs() < 0.05, "pitch {before} became {after}");
        }
    }

    /// Fetches native voices for de, fr, es and pt through the real `sayer` path, speaks a sentence
    /// in each language, and (when UNIMATRIX_SPEECH_HELPER and UNIMATRIX_SPEECH_MODEL are set)
    /// transcribes them back through Fluid Speech Pro to confirm native intelligibility.
    #[tokio::test]
    #[ignore = "needs Phonon's files and network access to fetch voices"]
    async fn native_voices_fetch_and_speak_all_five_languages() {
        let source = PathBuf::from(std::env::var("UNIMATRIX_PHONON").expect("UNIMATRIX_PHONON"));
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("phonon").join(REVISION);
        std::fs::create_dir_all(&dir).unwrap();
        for (name, _, _) in VoiceQuality::Q4k.files() {
            std::fs::copy(source.join(name), dir.join(name)).unwrap();
        }
        let speaker = Arc::new(phonon_speaker_for_test(root.path()));
        let say = crate::speech::sayer(speaker.clone());
        let stt = match (std::env::var_os("UNIMATRIX_SPEECH_HELPER"), std::env::var_os("UNIMATRIX_SPEECH_MODEL")) {
            (Some(helper), Some(model)) => Some((PathBuf::from(helper), PathBuf::from(model), crate::speech::Hearing::default())),
            _ => None,
        };
        let resample_24k_to_16k = |samples: &[f32]| -> Vec<u8> {
            let out_len = samples.len() * 2 / 3;
            let mut bytes = Vec::with_capacity(out_len * 2);
            for i in 0..out_len {
                let pos = i as f64 * 1.5;
                let lo = (pos.floor() as usize).min(samples.len().saturating_sub(1));
                let hi = (lo + 1).min(samples.len().saturating_sub(1));
                let frac = (pos - lo as f64) as f32;
                let value = samples[lo] * (1.0 - frac) + samples[hi] * frac;
                let pcm = (value.clamp(-1.0, 1.0) * 32767.0) as i16;
                bytes.extend_from_slice(&pcm.to_le_bytes());
            }
            bytes
        };
        for (lang, slot, expected_voice, sentence) in [
            ("en", None, "default", "Good morning Robin, all seven tests passed."),
            ("de", None, "default-de", "Guten Morgen Robin, alle sieben Tests sind bestanden."),
            ("de", Some("miles"), "miles-de", "Alles klar, dein Deutsch wurde sauber erkannt."),
            ("fr", None, "default-fr", "Bonjour Robin, tous les tests ont réussi."),
            ("es", None, "default-es", "Buenos días Robin, todas las pruebas pasaron correctamente."),
            ("pt", None, "default-pt", "Bom dia Robin, todos os testes passaram com sucesso."),
        ] {
            let spoken = say(sentence.into(), slot.map(str::to_string), Some(lang.into())).await.unwrap();
            let seconds = spoken.samples.len() as f32 / spoken.rate as f32;
            assert_eq!(spoken.rate, 24_000);
            assert_eq!(spoken.voice, expected_voice, "{lang}/{slot:?}");
            assert!(seconds > 0.8, "{lang}: {seconds} s");
            if let Some((helper, model, hearing)) = &stt {
                let pcm = resample_24k_to_16k(&spoken.samples);
                let heard = hearing.hear(helper, model, &pcm, false).await.unwrap().text;
                println!("[{lang} / {}] ({seconds:.2}s) said: {sentence:?} -> heard: {heard:?}", spoken.voice);
            } else {
                println!("[{lang} / {}] ({seconds:.2}s) said: {sentence:?}", spoken.voice);
            }
        }
    }
}
