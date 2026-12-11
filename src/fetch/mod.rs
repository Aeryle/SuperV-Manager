//! Downloads installation images, and refuses to keep one that cannot be
//! proven genuine.
//!
//! This is the only part of the application that talks to the network, so
//! it is deliberately strict:
//!
//! 1. Only `https://` addresses are ever requested, redirects included.
//! 2. What proves the image is fetched first and checked against the
//!    project's signing key, which is built into the application
//!    ([`verify`]): a signed checksum list, or a signature of the image
//!    itself.
//! 3. The image is downloaded to a `.part` file while its SHA-256 is
//!    computed.
//! 4. The file gets its real name only if it is the one that was signed.
//!    Anything else is deleted.
//!
//! An image that is already on disk goes through the same check before it
//! is used again.
//!
//! Microsoft signs nothing of the kind for its evaluation images, so those
//! get the strongest treatment that is left ([`fetch_microsoft`]): the
//! download never leaves Microsoft's own servers, has to be complete, and
//! has to be a Windows installation disc. What that does and does not prove
//! is said plainly in the interface.
//!
//! For the Windows 11 and Windows 10 images that people download from
//! Microsoft themselves, Microsoft does publish checksums, on the download
//! pages. [`check_windows_image`] compares a file with those.

pub mod verify;

use sha2::{Digest, Sha256};
use std::cell::RefCell;
use std::fs;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use verify::{PinnedKey, Signer};

/// An installation image that can be downloaded and checked.
pub struct ImageSource {
    pub id: &'static str,
    pub title: &'static str,
    /// Roughly how much will be downloaded, for the dialog.
    pub approx_size: u64,
    pub origin: Origin,
}

/// Where an image comes from, and with it how it is checked.
pub enum Origin {
    /// A project that signs what it publishes.
    Signed(Signed),
    /// Microsoft's Evaluation Center, which does not.
    Microsoft(Microsoft),
}

pub struct Signed {
    /// The folder the files are in, or the folder of all releases when
    /// `newest` is set. Always `https://` and ends with `/`.
    pub base: &'static str,
    /// `Some(rest)`: the files are in `<base><newest version>/<rest>`.
    pub newest: Option<&'static str>,
    /// The keys that may sign, each with the release it is for. An empty
    /// release means every release.
    pub keys: &'static [(&'static str, &'static PinnedKey)],
    pub proof: Proof,
    /// The image is the newest `<prefix><version><suffix>` on offer.
    pub prefix: &'static str,
    pub suffix: &'static str,
}

/// What a project signs.
pub enum Proof {
    /// A checksum list, with a detached signature beside it.
    List { sums: &'static str, signature: &'static str },
    /// A checksum list that carries its signature inside, and whose name
    /// `<prefix><version><suffix>` has to be looked up in the folder.
    SignedList { prefix: &'static str, suffix: &'static str },
    /// The image itself, with a detached signature `<image>.sig`. `names`
    /// is an unsigned list that only tells what the current image is called.
    Image { names: &'static str },
}

/// An evaluation image from Microsoft, in several languages.
pub struct Microsoft {
    links: Links,
    /// How many days the evaluation runs.
    pub days: u32,
}

/// Microsoft's download links ("fwlink"), as its Evaluation Center lists them.
enum Links {
    /// One link per language.
    Each(&'static [(&'static str, u32)]),
    /// One link that is told the language.
    Told { id: u32, languages: &'static [&'static str] },
}

/// The Windows language code of a language, and its country, as Microsoft's
/// older links expect them.
fn windows_locale(language: &str) -> Option<(&'static str, &'static str)> {
    Some(match language {
        "en-us" => ("0x409", "US"),
        "en-gb" => ("0x809", "GB"),
        "fr-fr" => ("0x40c", "FR"),
        "de-de" => ("0x407", "DE"),
        "it-it" => ("0x410", "IT"),
        "es-es" => ("0x40a", "ES"),
        "pt-br" => ("0x416", "BR"),
        "ru-ru" => ("0x419", "RU"),
        "ja-jp" => ("0x411", "JP"),
        "ko-kr" => ("0x412", "KR"),
        "zh-cn" => ("0x804", "CN"),
        "zh-tw" => ("0x404", "TW"),
        _ => return None,
    })
}

/// What a language is called in the dialog. Written in Latin letters only,
/// which is what the application's font has.
pub fn language_name(language: &str) -> &'static str {
    match language {
        "en-us" => "English (United States)",
        "en-gb" => "English (United Kingdom)",
        "fr-fr" => "Français",
        "de-de" => "Deutsch",
        "it-it" => "Italiano",
        "es-es" => "Español",
        "pt-br" => "Português (Brasil)",
        "ru-ru" => "Russian",
        "ja-jp" => "Japanese",
        "ko-kr" => "Korean",
        "zh-cn" => "Chinese (Simplified)",
        "zh-tw" => "Chinese (Traditional)",
        _ => "?",
    }
}

impl Microsoft {
    /// The languages the image exists in, as lower case tags ("en-us").
    pub fn languages(&self) -> Vec<&'static str> {
        match &self.links {
            Links::Each(links) => links.iter().map(|(language, _)| *language).collect(),
            Links::Told { languages, .. } => languages.to_vec(),
        }
    }

    /// The language to offer first on a PC set up for `culture` ("fr-FR"):
    /// that one, else the same language of another country, else English.
    pub fn best_language(&self, culture: &str) -> &'static str {
        let culture = culture.to_ascii_lowercase();
        let languages = self.languages();
        let primary = culture.split('-').next().unwrap_or_default();
        languages
            .iter()
            .find(|language| **language == culture)
            .or_else(|| languages.iter().find(|language| !primary.is_empty() && language.split('-').next() == Some(primary)))
            .or_else(|| languages.iter().find(|language| **language == "en-us"))
            .or(languages.first())
            .copied()
            .unwrap_or("en-us")
    }

    /// Microsoft's download link for one language.
    pub fn link(&self, language: &str) -> Option<String> {
        match &self.links {
            Links::Each(links) => {
                let (_, id) = links.iter().find(|(known, _)| *known == language)?;
                Some(format!("https://go.microsoft.com/fwlink/?linkid={id}&clcid=0x409&culture=en-us&country=us"))
            }
            Links::Told { id, languages } => {
                let language = languages.iter().find(|known| **known == language)?;
                let (code, country) = windows_locale(language)?;
                Some(format!("https://go.microsoft.com/fwlink/p/?LinkID={id}&clcid={code}&culture={language}&country={country}"))
            }
        }
    }
}

impl ImageSource {
    /// Who publishes the image, for messages.
    pub fn publisher(&self) -> &'static str {
        match &self.origin {
            Origin::Signed(signed) => signed.keys.first().map_or("?", |(_, key)| key.owner),
            Origin::Microsoft(_) => "Microsoft",
        }
    }

    /// The signing keys built in for this image. Empty for Microsoft.
    pub fn keys(&self) -> Vec<&'static PinnedKey> {
        match &self.origin {
            Origin::Signed(signed) => signed.keys.iter().map(|(_, key)| *key).collect(),
            Origin::Microsoft(_) => Vec::new(),
        }
    }

    pub fn microsoft(&self) -> Option<&Microsoft> {
        match &self.origin {
            Origin::Microsoft(microsoft) => Some(microsoft),
            Origin::Signed(_) => None,
        }
    }
}

const MB: u64 = crate::util::MB;

/// The languages Microsoft's older evaluation links know.
const SERVER_LANGUAGES: &[&str] = &["en-us", "fr-fr", "de-de", "it-it", "es-es", "ru-ru", "ja-jp", "zh-cn"];

static UBUNTU_KEYS: [(&str, &PinnedKey); 1] = [("", &verify::UBUNTU)];
static DEBIAN_KEYS: [(&str, &PinnedKey); 1] = [("", &verify::DEBIAN)];
static KALI_KEYS: [(&str, &PinnedKey); 1] = [("", &verify::KALI)];
static MINT_KEYS: [(&str, &PinnedKey); 1] = [("", &verify::MINT)];
static ARCH_KEYS: [(&str, &PinnedKey); 1] = [("", &verify::ARCH)];
// Only releases whose key is known here can be offered.
static FEDORA_KEYS: [(&str, &PinnedKey); 2] = [("45", &verify::FEDORA_45), ("46", &verify::FEDORA_46)];

const fn ubuntu(id: &'static str, title: &'static str, suffix: &'static str, approx_size: u64) -> ImageSource {
    ImageSource {
        id,
        title,
        approx_size,
        origin: Origin::Signed(Signed {
            base: "https://releases.ubuntu.com/26.04/",
            newest: None,
            keys: &UBUNTU_KEYS,
            proof: Proof::List { sums: "SHA256SUMS", signature: "SHA256SUMS.gpg" },
            prefix: "ubuntu-",
            suffix,
        }),
    }
}

/// A Windows Server evaluation from one of Microsoft's older links.
const fn server(id: &'static str, title: &'static str, link: u32, approx_size: u64) -> ImageSource {
    ImageSource {
        id,
        title,
        approx_size,
        origin: Origin::Microsoft(Microsoft {
            links: Links::Told { id: link, languages: SERVER_LANGUAGES },
            days: 180,
        }),
    }
}

// The link numbers are the ones on Microsoft's Evaluation Center pages
// (microsoft.com/evalcenter), read on 2026-12-10.
pub static CATALOG: &[ImageSource] = &[
    ubuntu("ubuntu-desktop", "Ubuntu Desktop 26.04 LTS", "-desktop-amd64.iso", 6_200 * MB),
    ubuntu("ubuntu-server", "Ubuntu Server 26.04 LTS", "-live-server-amd64.iso", 2_800 * MB),
    ImageSource {
        id: "debian",
        title: "Debian (network installer)",
        approx_size: 760 * MB,
        origin: Origin::Signed(Signed {
            base: "https://cdimage.debian.org/debian-cd/current/amd64/iso-cd/",
            newest: None,
            keys: &DEBIAN_KEYS,
            proof: Proof::List { sums: "SHA256SUMS", signature: "SHA256SUMS.sign" },
            prefix: "debian-",
            suffix: "-amd64-netinst.iso",
        }),
    },
    ImageSource {
        id: "kali",
        title: "Kali Linux (installer)",
        approx_size: 4_800 * MB,
        origin: Origin::Signed(Signed {
            base: "https://kali.download/base-images/current/",
            newest: None,
            keys: &KALI_KEYS,
            proof: Proof::List { sums: "SHA256SUMS", signature: "SHA256SUMS.gpg" },
            prefix: "kali-linux-",
            suffix: "-installer-amd64.iso",
        }),
    },
    ImageSource {
        id: "mint",
        title: "Linux Mint (Cinnamon)",
        approx_size: 2_950 * MB,
        origin: Origin::Signed(Signed {
            // Linux Mint has no download server of its own; this is one of
            // the mirrors it lists. The signature is what is trusted.
            base: "https://mirrors.edge.kernel.org/linuxmint/stable/",
            newest: Some(""),
            keys: &MINT_KEYS,
            proof: Proof::List { sums: "sha256sum.txt", signature: "sha256sum.txt.gpg" },
            prefix: "linuxmint-",
            suffix: "-cinnamon-64bit.iso",
        }),
    },
    ImageSource {
        id: "fedora",
        title: "Fedora Workstation",
        approx_size: 2_800 * MB,
        origin: Origin::Signed(Signed {
            base: "https://dl.fedoraproject.org/pub/fedora/linux/releases/",
            newest: Some("Workstation/x86_64/iso/"),
            keys: &FEDORA_KEYS,
            proof: Proof::SignedList { prefix: "Fedora-Workstation-", suffix: "-x86_64-CHECKSUM" },
            prefix: "Fedora-Workstation-Live-",
            suffix: ".x86_64.iso",
        }),
    },
    ImageSource {
        id: "arch",
        title: "Arch Linux",
        approx_size: 1_270 * MB,
        origin: Origin::Signed(Signed {
            base: "https://geo.mirror.pkgbuild.com/iso/latest/",
            newest: None,
            keys: &ARCH_KEYS,
            proof: Proof::Image { names: "sha256sums.txt" },
            prefix: "archlinux-",
            suffix: "-x86_64.iso",
        }),
    },
    ImageSource {
        id: "windows-11",
        title: "Windows 11 Enterprise (evaluation)",
        approx_size: 7_850 * MB,
        origin: Origin::Microsoft(Microsoft {
            links: Links::Each(&[
                ("en-us", 2382600),
                ("en-gb", 2382700),
                ("fr-fr", 2382602),
                ("de-de", 2382603),
                ("it-it", 2382803),
                ("es-es", 2382805),
                ("pt-br", 2382605),
                ("ja-jp", 2382604),
                ("ko-kr", 2382804),
                ("zh-cn", 2382601),
                ("zh-tw", 2382802),
            ]),
            days: 90,
        }),
    },
    ImageSource {
        id: "windows-10",
        title: "Windows 10 Enterprise (evaluation)",
        approx_size: 5_300 * MB,
        origin: Origin::Microsoft(Microsoft {
            links: Links::Told {
                id: 2208844,
                languages: &["en-us", "en-gb", "fr-fr", "de-de", "it-it", "es-es", "pt-br", "ja-jp", "ko-kr", "zh-cn", "zh-tw"],
            },
            days: 90,
        }),
    },
    ImageSource {
        id: "windows-server-2025",
        title: "Windows Server 2025 (evaluation)",
        approx_size: 7_800 * MB,
        origin: Origin::Microsoft(Microsoft {
            links: Links::Each(&[
                ("en-us", 2345730),
                ("fr-fr", 2345733),
                ("de-de", 2345827),
                ("it-it", 2345927),
                ("es-es", 2345734),
                ("ru-ru", 2345829),
                ("ja-jp", 2345828),
                ("zh-cn", 2345732),
            ]),
            days: 180,
        }),
    },
    server("windows-server-2022", "Windows Server 2022 (evaluation)", 2195280, 4_800 * MB),
    server("windows-server-2019", "Windows Server 2019 (evaluation)", 2195167, 5_400 * MB),
    server("windows-server-2016", "Windows Server 2016 (evaluation)", 2195174, 6_650 * MB),
    server("windows-server-2012-r2", "Windows Server 2012 R2 (evaluation)", 2195443, 4_350 * MB),
];

pub fn source(id: &str) -> Option<&'static ImageSource> {
    CATALOG.iter().find(|source| source.id == id)
}

/// Lets the interface stop a download. Compares equal to every other flag,
/// so that it can sit inside an action without affecting comparisons.
#[derive(Clone, Default)]
pub struct CancelFlag(Arc<AtomicBool>);

impl CancelFlag {
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Relaxed);
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}

impl std::fmt::Debug for CancelFlag {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "CancelFlag({})", self.is_cancelled())
    }
}

impl PartialEq for CancelFlag {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl serde::Serialize for CancelFlag {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_unit()
    }
}

pub const CANCELLED: &str = "The download was cancelled.";

/// An open download.
pub struct Opened {
    /// How many bytes the whole file has, when the server says.
    pub total: Option<u64>,
    /// Whether the server continues at the offset that was asked for. If
    /// not, the body starts at the beginning of the file.
    pub resumed: bool,
    /// The server's name for this exact version of the file (its entity
    /// tag), if it gives a dependable one.
    pub tag: Option<String>,
    pub body: Box<dyn Read>,
}

/// The answer to a single request.
pub enum Hop {
    Body(Opened),
    /// The server sends us to another address.
    Elsewhere(String),
}

/// How files are fetched. The real one is [`Https`]; tests use their own.
pub trait Transport {
    /// Opens `url`, if possible continuing at byte `from`.
    fn open(&self, url: &str, from: u64) -> Result<Opened, String>;

    /// Asks for `url` without following a redirection, so that the caller
    /// decides where it lets itself be sent. With `tag`, the download only
    /// continues at `from` if the file is still the version of that tag;
    /// otherwise it starts over.
    fn hop(&self, url: &str, from: u64, tag: Option<&str>) -> Result<Hop, String>;
}

/// The only transport the application uses: HTTPS with the certificate
/// store of the operating system, and nothing but HTTPS.
pub struct Https {
    agent: ureq::Agent,
    /// Follows no redirection.
    single: ureq::Agent,
}

impl Https {
    pub fn new() -> Self {
        use std::time::Duration;
        use ureq::tls::{RootCerts, TlsConfig, TlsProvider};
        let agent = |redirects: u32| {
            let tls = TlsConfig::builder()
                .provider(TlsProvider::NativeTls)
                .root_certs(RootCerts::PlatformVerifier)
                .build();
            let config = ureq::Agent::config_builder()
                .https_only(true)
                .max_redirects(redirects)
                .tls_config(tls)
                .timeout_resolve(Some(Duration::from_secs(20)))
                .timeout_connect(Some(Duration::from_secs(20)))
                .timeout_recv_response(Some(Duration::from_secs(40)))
                // A whole image has to fit; a stalled download is cancelled by hand.
                .timeout_recv_body(Some(Duration::from_secs(12 * 3600)))
                // Says nothing about the user, the PC or the application.
                .user_agent("image-fetch/1.0")
                .build();
            config.new_agent()
        };
        Self {
            agent: agent(5),
            single: agent(0),
        }
    }

    /// One request. A server that cannot continue where asked (the part on
    /// disk is as long as the file, or longer) is asked for the whole file.
    fn request(&self, agent: &ureq::Agent, url: &str, from: u64, tag: Option<&str>) -> Result<ureq::http::Response<ureq::Body>, String> {
        if !url.starts_with("https://") {
            return Err(t!("Refusing to download over an unprotected connection: {url}", url = url));
        }
        let call = |from: u64| {
            let mut request = agent.get(url);
            if from > 0 {
                request = request.header("Range", format!("bytes={from}-"));
                if let Some(tag) = tag {
                    request = request.header("If-Range", tag);
                }
            }
            request.call()
        };
        let response = match call(from) {
            Err(ureq::Error::StatusCode(416)) if from > 0 => call(0),
            other => other,
        };
        response.map_err(|e| match e {
            ureq::Error::StatusCode(code) => t!("The server answered with error {code} for {url}", code = code, url = url),
            other => t!("Could not download {url}: {error}", url = url, error = other),
        })
    }
}

/// `Content-Range: bytes 100-999/1000` → 1000.
fn range_total(header: &str) -> Option<u64> {
    header.rsplit_once('/')?.1.trim().parse().ok()
}

/// An entity tag that can be relied on to tell two versions of a file
/// apart: a strong one, of a sensible form.
fn dependable_tag(tag: &str) -> Option<String> {
    let tag = tag.trim();
    let ok = tag.len() >= 3
        && tag.len() <= 200
        && tag.starts_with('"')
        && tag.ends_with('"')
        && tag.chars().all(|c| c.is_ascii_graphic());
    ok.then(|| tag.to_owned())
}

fn header(response: &ureq::http::Response<ureq::Body>, name: &str) -> Option<String> {
    response
        .headers()
        .get(name)
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned)
}

fn opened(response: ureq::http::Response<ureq::Body>, from: u64) -> Opened {
    let resumed = from > 0 && response.status().as_u16() == 206;
    let total = if resumed {
        header(&response, "content-range").as_deref().and_then(range_total)
    } else {
        header(&response, "content-length").and_then(|v| v.trim().parse().ok())
    };
    let tag = header(&response, "etag").as_deref().and_then(dependable_tag);
    Opened {
        total,
        resumed,
        tag,
        body: Box::new(response.into_body().into_reader()),
    }
}

impl Transport for Https {
    fn open(&self, url: &str, from: u64) -> Result<Opened, String> {
        Ok(opened(self.request(&self.agent, url, from, None)?, from))
    }

    fn hop(&self, url: &str, from: u64, tag: Option<&str>) -> Result<Hop, String> {
        let response = self.request(&self.single, url, from, tag)?;
        if response.status().is_redirection() {
            return match header(&response, "location") {
                Some(next) if next.starts_with("https://") => Ok(Hop::Elsewhere(next)),
                Some(next) => Err(t!("Refusing to download over an unprotected connection: {url}", url = next)),
                None => Err(t!("The server answered with error {code} for {url}", code = response.status().as_u16(), url = url)),
            };
        }
        Ok(Hop::Body(opened(response, from)))
    }
}

/// What vouches for a downloaded image.
#[derive(Clone, Debug, PartialEq)]
pub enum Vouched {
    /// A signature by the project's key, which is built into the application.
    Signature(Signer),
    /// Nothing but where it came from: Microsoft's own server `host`, over
    /// a connection that proved to be that server. Microsoft publishes no
    /// signature or checksum to compare an evaluation image with.
    Microsoft { host: String },
}

/// What a finished, checked download looks like.
#[derive(Clone, Debug, PartialEq)]
pub struct Fetched {
    pub path: PathBuf,
    pub file_name: String,
    pub size: u64,
    pub sha256: String,
    pub vouched: Vouched,
    /// The checked copy that was already on disk was used; the image was
    /// not downloaded again.
    pub reused: bool,
}

/// What a download is doing, for the progress display.
#[derive(Clone, Debug, PartialEq)]
pub struct Step {
    pub percent: Option<u8>,
    pub message: String,
}

fn step(progress: &mut dyn FnMut(Step), percent: Option<u8>, message: impl Into<String>) {
    progress(Step {
        percent,
        message: message.into(),
    });
}

/// Fetches a small file whole. `limit` bounds what a server can make us hold.
fn small(transport: &dyn Transport, url: &str, limit: u64) -> Result<Vec<u8>, String> {
    whole(transport.open(url, 0)?, url, limit)
}

/// Reads all of a small download.
fn whole(opened: Opened, url: &str, limit: u64) -> Result<Vec<u8>, String> {
    let mut data = Vec::new();
    opened
        .body
        .take(limit + 1)
        .read_to_end(&mut data)
        .map_err(|e| t!("Could not download {url}: {error}", url = url, error = e))?;
    if data.len() as u64 > limit {
        return Err(format!("{url} is far larger than such a file should be."));
    }
    Ok(data)
}

const CHUNK: usize = 256 * 1024;
const LIST_LIMIT: u64 = 1024 * 1024;
const SIGNATURE_LIMIT: u64 = 64 * 1024;
/// Folder listings of busy mirrors can be long.
const LISTING_LIMIT: u64 = 4 * 1024 * 1024;

/// SHA-256 of the first `length` bytes of an open file.
fn hash_prefix(
    file: &mut fs::File,
    length: u64,
    hasher: &mut Sha256,
    cancel: &CancelFlag,
    mut seen: impl FnMut(u64),
) -> Result<(), String> {
    file.seek(SeekFrom::Start(0)).map_err(|e| e.to_string())?;
    let mut buffer = vec![0u8; CHUNK];
    let mut done = 0u64;
    while done < length {
        if cancel.is_cancelled() {
            return Err(CANCELLED.to_owned());
        }
        let want = buffer.len().min((length - done) as usize);
        let n = file.read(&mut buffer[..want]).map_err(|e| e.to_string())?;
        if n == 0 {
            return Err(t!("The file is shorter than expected.").to_owned());
        }
        hasher.update(&buffer[..n]);
        done += n as u64;
        seen(done);
    }
    Ok(())
}

fn percent(done: u64, total: u64) -> Option<u8> {
    (total > 0).then(|| (done.saturating_mul(100) / total).min(100) as u8)
}

fn digest(hasher: Sha256) -> [u8; 32] {
    hasher.finalize().into()
}

/// The largest image the application will write. Far above any real one; it
/// only keeps a misbehaving server from filling the disk.
const MAX_IMAGE: u64 = 24 * crate::util::GB;

/// Brings the part file `part` up to the whole of `file_name` and returns
/// its size and SHA-256. An earlier, interrupted attempt is continued where
/// the server can do that.
///
/// `open` opens the download at an offset. `whole` is asked whether a part
/// that is already on disk is the entire file, in which case nothing is
/// requested at all.
fn download(
    open: &mut dyn FnMut(u64) -> Result<Opened, String>,
    whole: &dyn Fn(u64, &[u8; 32]) -> bool,
    part: &Path,
    file_name: &str,
    cancel: &CancelFlag,
    progress: &mut dyn FnMut(Step),
) -> Result<(u64, [u8; 32]), String> {
    let have = fs::metadata(part).map(|m| m.len()).unwrap_or(0);
    let mut file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(part)
        .map_err(|e| t!("Could not write {path}: {error}", path = part.display(), error = e))?;

    let mut hasher = Sha256::new();
    if have > 0 {
        hash_prefix(&mut file, have, &mut hasher, cancel, |done| {
            step(progress, percent(done, have), t!("Checking what was already downloaded of {file}", file = file_name));
        })?;
        let so_far = digest(hasher.clone());
        if whole(have, &so_far) {
            return Ok((have, so_far));
        }
    }

    step(progress, None, t!("Downloading {file}", file = file_name));
    let opened = open(have)?;
    let mut done = 0u64;
    if opened.resumed && have > 0 {
        file.seek(SeekFrom::Start(have)).map_err(|e| e.to_string())?;
        done = have;
    } else {
        hasher = Sha256::new();
        file.set_len(0).map_err(|e| e.to_string())?;
        file.seek(SeekFrom::Start(0)).map_err(|e| e.to_string())?;
    }
    let total = opened.total.filter(|total| *total >= done);

    let mut body = opened.body;
    let mut buffer = vec![0u8; CHUNK];
    let mut last_shown = None;
    let outcome = loop {
        if cancel.is_cancelled() {
            break Err(CANCELLED.to_owned());
        }
        let n = match body.read(&mut buffer) {
            Ok(0) => break Ok(()),
            Ok(n) => n,
            Err(e) => break Err(t!("The download of {file} was interrupted: {error}", file = file_name, error = e)),
        };
        if done + n as u64 > MAX_IMAGE {
            break Err(format!("{file_name} is far larger than an installation image should be."));
        }
        if let Err(e) = file.write_all(&buffer[..n]) {
            break Err(t!("Could not write {path}: {error}", path = part.display(), error = e));
        }
        hasher.update(&buffer[..n]);
        done += n as u64;
        let shown = total.and_then(|total| percent(done, total));
        if shown != last_shown || total.is_none() {
            last_shown = shown;
            let so_far = crate::util::fmt_bytes(done);
            let message = match total {
                Some(total) => t!("Downloading {file}: {done} of {total}", file = file_name, done = so_far, total = crate::util::fmt_bytes(total)),
                None => t!("Downloading {file}: {done}", file = file_name, done = so_far),
            };
            step(progress, shown, message);
        }
    };
    let flushed = file.flush().and_then(|()| file.sync_all());
    drop(file);
    // An interrupted download keeps its part file, so it can be continued.
    outcome?;
    flushed.map_err(|e| t!("Could not write {path}: {error}", path = part.display(), error = e))?;
    Ok((done, digest(hasher)))
}

/// Downloads the current image of `source` into `folder` and checks it, or
/// checks the copy that is already there. `language` chooses among the
/// languages of a Microsoft image and is ignored for the others.
///
/// On any error nothing with the image's real name is left behind that did
/// not pass. `now` is the current time in seconds since 1970.
pub fn fetch_image(
    transport: &dyn Transport,
    source: &ImageSource,
    language: &str,
    folder: &Path,
    cancel: &CancelFlag,
    progress: &mut dyn FnMut(Step),
    now: i64,
) -> Result<Fetched, String> {
    match &source.origin {
        Origin::Signed(signed) => fetch_signed(transport, source, signed, folder, cancel, progress, now),
        Origin::Microsoft(microsoft) => fetch_microsoft(transport, source, microsoft, language, folder, cancel, progress),
    }
}

/// The first key that accepts, or the reason the last one did not.
fn any_key<T>(keys: &[&PinnedKey], mut check: impl FnMut(&PinnedKey) -> Result<T, String>) -> Result<T, String> {
    let mut refusal = t!("This image has no signing key.").to_owned();
    for key in keys {
        match check(key) {
            Ok(good) => return Ok(good),
            Err(e) => refusal = e,
        }
    }
    Err(refusal)
}

/// Reads a file for a signature check, showing how far it is and stopping
/// when the download is cancelled.
struct Watched<'a, 'b> {
    file: fs::File,
    done: u64,
    total: u64,
    shown: Option<u8>,
    message: &'a str,
    cancel: &'a CancelFlag,
    progress: &'a RefCell<&'b mut dyn FnMut(Step)>,
}

impl Read for Watched<'_, '_> {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        if self.cancel.is_cancelled() {
            return Err(std::io::Error::other(CANCELLED));
        }
        let n = self.file.read(buffer)?;
        self.done += n as u64;
        let shown = percent(self.done, self.total);
        if shown != self.shown {
            self.shown = shown;
            (self.progress.borrow_mut())(Step {
                percent: shown,
                message: self.message.to_owned(),
            });
        }
        Ok(n)
    }
}

/// Checks the signature `signature` of the file at `path`.
fn file_signed(
    keys: &[&PinnedKey],
    path: &Path,
    file_name: &str,
    signature: &[u8],
    cancel: &CancelFlag,
    progress: &mut dyn FnMut(Step),
    now: i64,
) -> Result<Signer, String> {
    let total = fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    let owner = keys.first().map_or("?", |key| key.owner);
    let message = t!("Checking the signature of {owner} on {file}", owner = owner, file = file_name);
    let progress = RefCell::new(progress);
    let result = any_key(keys, |key| {
        let open = || {
            let file = fs::File::open(path).ok()?;
            Some(std::io::BufReader::with_capacity(
                CHUNK,
                Watched {
                    file,
                    done: 0,
                    total,
                    shown: None,
                    message: &message,
                    cancel,
                    progress: &progress,
                },
            ))
        };
        verify::verify_detached_stream(key, file_name, open, signature, now)
    });
    if cancel.is_cancelled() {
        return Err(CANCELLED.to_owned());
    }
    result
}

/// What proves that a file is the image that was looked for.
enum Expected {
    /// Its checksum, from a signed list.
    Checksum([u8; 32], Signer),
    /// A signature of the image itself. The checksum comes from an unsigned
    /// list and only tells whether a part on disk is complete.
    Signature(Vec<u8>, [u8; 32]),
}

/// The current image of a project: where it is and what proves it.
struct Found {
    /// The folder it is in; ends with `/`.
    base: String,
    file_name: String,
    keys: Vec<&'static PinnedKey>,
    expected: Expected,
}

/// Finds the current image of a project that signs, and fetches and checks
/// whatever is signed apart from the image itself.
fn find_signed(
    transport: &dyn Transport,
    source: &ImageSource,
    signed: &Signed,
    cancel: &CancelFlag,
    progress: &mut dyn FnMut(Step),
    now: i64,
) -> Result<Found, String> {
    if !signed.base.starts_with("https://") || !signed.base.ends_with('/') {
        return Err(t!("This image has no protected download address.").to_owned());
    }
    let owner = source.publisher();
    let stop = || if cancel.is_cancelled() { Err(CANCELLED.to_owned()) } else { Ok(()) };

    // Which folder, and with it which keys.
    let for_release = |release: &str| -> Vec<&'static PinnedKey> {
        signed
            .keys
            .iter()
            .filter(|(wanted, _)| wanted.is_empty() || *wanted == release)
            .map(|(_, key)| *key)
            .collect()
    };
    let (base, keys) = match signed.newest {
        None => (signed.base.to_owned(), for_release("")),
        Some(rest) => {
            step(progress, None, t!("Looking for the newest release of {title}", title = source.title));
            let names = verify::listing(&small(transport, signed.base, LISTING_LIMIT)?);
            let release = verify::newest(&names, |name| !for_release(name).is_empty())
                .ok_or_else(|| t!("{owner} offers no release that this version of the application can verify.", owner = owner))?;
            (format!("{}{release}/{rest}", signed.base), for_release(release))
        }
    };
    stop()?;

    let missing = || t!("The signed checksum list of {owner} does not name the expected image.", owner = owner);
    let (file_name, expected) = match signed.proof {
        Proof::List { sums, signature } => {
            step(progress, None, t!("Getting the signed checksum list from {owner}", owner = owner));
            let sums = small(transport, &format!("{base}{sums}"), LIST_LIMIT)?;
            let signature = small(transport, &format!("{base}{signature}"), SIGNATURE_LIMIT)?;
            stop()?;
            step(progress, None, t!("Checking the signature of {owner}", owner = owner));
            let signer = any_key(&keys, |key| verify::verify_detached(key, &sums, &signature, now))?;
            // Only now is the list trusted enough to be read.
            let entries = verify::parse_sums(&sums)?;
            let entry = verify::pick(&entries, signed.prefix, signed.suffix).ok_or_else(missing)?;
            (entry.file_name.clone(), Expected::Checksum(entry.sha256, signer))
        }
        Proof::SignedList { prefix, suffix } => {
            step(progress, None, t!("Getting the signed checksum list from {owner}", owner = owner));
            let names = verify::listing(&small(transport, &base, LISTING_LIMIT)?);
            let list = verify::newest_named(&names, prefix, suffix)
                .ok_or_else(|| t!("{owner} does not offer a checksum list where one is expected.", owner = owner))?;
            let document = small(transport, &format!("{base}{list}"), LIST_LIMIT)?;
            stop()?;
            step(progress, None, t!("Checking the signature of {owner}", owner = owner));
            let (signer, text) = any_key(&keys, |key| verify::verify_clearsigned(key, &document, now))?;
            // Only the text that was signed is read, not the file around it.
            let entries = verify::parse_sums(text.as_bytes())?;
            let entry = verify::pick(&entries, signed.prefix, signed.suffix).ok_or_else(missing)?;
            (entry.file_name.clone(), Expected::Checksum(entry.sha256, signer))
        }
        Proof::Image { names } => {
            step(progress, None, t!("Asking {owner} for its current image", owner = owner));
            let entries = verify::parse_sums(&small(transport, &format!("{base}{names}"), LIST_LIMIT)?)?;
            let entry = verify::pick(&entries, signed.prefix, signed.suffix)
                .ok_or_else(|| t!("{owner} does not name the expected image.", owner = owner))?;
            let signature = small(transport, &format!("{base}{}.sig", entry.file_name), SIGNATURE_LIMIT)?;
            stop()?;
            (entry.file_name.clone(), Expected::Signature(signature, entry.sha256))
        }
    };
    Ok(Found {
        base,
        file_name,
        keys,
        expected,
    })
}

/// The image of a project that signs: nothing is kept that its key does
/// not vouch for.
fn fetch_signed(
    transport: &dyn Transport,
    source: &ImageSource,
    signed: &Signed,
    folder: &Path,
    cancel: &CancelFlag,
    progress: &mut dyn FnMut(Step),
    now: i64,
) -> Result<Fetched, String> {
    let owner = source.publisher();
    let Found {
        base,
        file_name,
        keys,
        expected,
    } = find_signed(transport, source, signed, cancel, progress, now)?;

    fs::create_dir_all(folder)
        .map_err(|e| t!("Could not create {path}: {error}", path = folder.display(), error = e))?;
    let path = folder.join(&file_name);
    let part = folder.join(format!("{file_name}.part"));
    let fetched = |size: u64, sha256: &[u8; 32], signer: Signer, reused: bool| Fetched {
        path: path.clone(),
        file_name: file_name.clone(),
        size,
        sha256: verify::hex(sha256),
        vouched: Vouched::Signature(signer),
        reused,
    };

    // A copy from an earlier download is checked like a fresh one.
    if let Ok(mut existing) = fs::File::open(&path) {
        let size = existing.metadata().map(|m| m.len()).unwrap_or(0);
        let mut hasher = Sha256::new();
        hash_prefix(&mut existing, size, &mut hasher, cancel, |done| {
            step(progress, percent(done, size), t!("Checking the copy of {file} on this PC", file = file_name));
        })?;
        drop(existing);
        let found = digest(hasher);
        let signer = match &expected {
            Expected::Checksum(sha256, signer) => (found == *sha256).then(|| signer.clone()),
            Expected::Signature(signature, _) => match file_signed(&keys, &path, &file_name, signature, cancel, progress, now) {
                Ok(signer) => Some(signer),
                Err(e) if e == CANCELLED => return Err(e),
                Err(_) => None,
            },
        };
        if let Some(signer) = signer {
            step(progress, Some(100), t!("{file} is genuine", file = file_name));
            return Ok(fetched(size, &found, signer, true));
        }
        // Damaged, outdated or tampered with: it must not be used.
        fs::remove_file(&path)
            .map_err(|e| format!("{} does not match its signature and could not be removed: {e}", path.display()))?;
    }

    let url = format!("{base}{file_name}");
    let listed = match &expected {
        Expected::Checksum(sha256, _) | Expected::Signature(_, sha256) => *sha256,
    };
    let (size, found) = download(
        &mut |from| transport.open(&url, from),
        &|_, so_far| *so_far == listed,
        &part,
        &file_name,
        cancel,
        progress,
    )?;

    let signer = match expected {
        Expected::Checksum(sha256, signer) => {
            step(progress, Some(100), t!("Comparing {file} with its signed checksum", file = file_name));
            if found != sha256 {
                let _ = fs::remove_file(&part);
                return Err(t!("{file} does not match the checksum signed by {owner}. The download was deleted; nothing was kept.", file = file_name, owner = owner));
            }
            signer
        }
        Expected::Signature(signature, _) => match file_signed(&keys, &part, &file_name, &signature, cancel, progress, now) {
            Ok(signer) => signer,
            // Cancelled during the check: the part stays, to be checked next time.
            Err(e) if e == CANCELLED => return Err(e),
            Err(e) => {
                let _ = fs::remove_file(&part);
                return Err(t!("{reason} The download was deleted; nothing was kept.", reason = e));
            }
        },
    };
    fs::rename(&part, &path)
        .map_err(|e| t!("Could not move the verified image into place: {error}", error = e))?;
    step(progress, Some(100), t!("{file} is genuine", file = file_name));
    Ok(fetched(size, &found, signer, false))
}

/// Whether `url` is an `https://` address of one of Microsoft's own
/// servers, written plainly: no port, no user name.
fn microsoft_address(url: &str) -> Option<String> {
    let rest = url.strip_prefix("https://")?;
    let host = rest.split(['/', '?', '#']).next()?.to_ascii_lowercase();
    let plain = !host.is_empty() && host.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-');
    let microsoft = host == "aka.ms" || host == "microsoft.com" || host.ends_with(".microsoft.com");
    (plain && microsoft).then_some(host)
}

/// Opens one of Microsoft's download links, following it only from one of
/// Microsoft's servers to another. Returns the address it ended at.
fn open_at_microsoft(transport: &dyn Transport, link: &str, from: u64, tag: Option<&str>) -> Result<(Opened, String), String> {
    let mut url = link.to_owned();
    for _ in 0..8 {
        if microsoft_address(&url).is_none() {
            return Err(t!("Microsoft's link leads away from Microsoft's own servers, to {url}. Nothing was downloaded.", url = url));
        }
        match transport.hop(&url, from, tag)? {
            Hop::Body(opened) => return Ok((opened, url)),
            Hop::Elsewhere(next) => url = next,
        }
    }
    Err(t!("Microsoft's link was passed on too many times.").to_owned())
}

/// The file an address ends in, if it is the plain name of an image.
fn image_name(url: &str) -> Option<String> {
    let path = url.split(['?', '#']).next()?;
    let name = path.rsplit('/').next()?;
    (verify::plain_file_name(name) && name.to_ascii_lowercase().ends_with(".iso")).then(|| name.to_owned())
}

/// An evaluation image from Microsoft.
///
/// Microsoft publishes no signature and no checksum for these, so there is
/// nothing of Microsoft's to compare the file with. What is made sure of:
///
/// * the link and every address it passes through belong to Microsoft, and
///   each connection proved to be that server (HTTPS);
/// * the file is the one that was asked for, complete to the byte, and an
///   interrupted download is only continued if the file on the server is
///   still the same version;
/// * it is a Windows installation disc for this kind of PC.
///
/// Its SHA-256 is recorded next to it. A copy on disk is used again only if
/// it still matches that record and the size Microsoft gives today.
fn fetch_microsoft(
    transport: &dyn Transport,
    source: &ImageSource,
    microsoft: &Microsoft,
    language: &str,
    folder: &Path,
    cancel: &CancelFlag,
    progress: &mut dyn FnMut(Step),
) -> Result<Fetched, String> {
    let title = source.title;
    let language = language.to_ascii_lowercase();
    let link = microsoft
        .link(&language)
        .ok_or_else(|| t!("Microsoft does not offer {title} in the language {language}.", title = title, language = language))?;

    step(progress, None, t!("Asking Microsoft for {title}", title = title));
    let (first, url) = open_at_microsoft(transport, &link, 0, None)?;
    let host = microsoft_address(&url).unwrap_or_default();
    let file_name = image_name(&url)
        .ok_or_else(|| t!("Microsoft's link for {title} does not lead to an installation image.", title = title))?;
    if !file_name.to_ascii_lowercase().contains(&language) {
        return Err(t!("Microsoft offered {file}, which is not the {language} image that was asked for.", file = file_name, language = language));
    }
    let total = first
        .total
        .filter(|total| *total > 0 && *total <= MAX_IMAGE)
        .ok_or_else(|| t!("Microsoft's server did not give a believable size for {file}.", file = file_name))?;
    if cancel.is_cancelled() {
        return Err(CANCELLED.to_owned());
    }

    fs::create_dir_all(folder)
        .map_err(|e| t!("Could not create {path}: {error}", path = folder.display(), error = e))?;
    let path = folder.join(&file_name);
    let part = folder.join(format!("{file_name}.part"));
    let part_tag = folder.join(format!("{file_name}.part.tag"));
    let record = folder.join(format!("{file_name}.sha256"));
    let fetched = |sha256: &[u8; 32], reused: bool| Fetched {
        path: path.clone(),
        file_name: file_name.clone(),
        size: total,
        sha256: verify::hex(sha256),
        vouched: Vouched::Microsoft { host: host.clone() },
        reused,
    };

    // A copy this application downloaded earlier is used again if it is
    // still what it was then and as large as the image is today.
    let recorded = fs::read(&record)
        .ok()
        .and_then(|text| verify::parse_sums(&text).ok())
        .and_then(|entries| entries.into_iter().find(|entry| entry.file_name == file_name))
        .map(|entry| entry.sha256);
    if let (Some(recorded), Ok(mut existing)) = (recorded, fs::File::open(&path)) {
        let size = existing.metadata().map(|m| m.len()).unwrap_or(0);
        if size == total {
            let mut hasher = Sha256::new();
            hash_prefix(&mut existing, size, &mut hasher, cancel, |done| {
                step(progress, percent(done, size), t!("Checking the copy of {file} on this PC", file = file_name));
            })?;
            if digest(hasher) == recorded {
                step(progress, Some(100), t!("{file} is unchanged since it was downloaded from Microsoft", file = file_name));
                return Ok(fetched(&recorded, true));
            }
        }
    }
    // Any other file of that name is replaced once the new one has passed.

    // A part on disk is only continued if it is a part of the very version
    // of the file that the server has now.
    let current = first.tag.clone();
    let known = fs::read_to_string(&part_tag).ok().as_deref().and_then(dependable_tag);
    let same_version = current.is_some() && current == known;
    let mut first = Some(first);
    let mut open = |from: u64| -> Result<Opened, String> {
        let opened = match (first.take(), from > 0 && same_version) {
            (Some(first), false) => first,
            (None, false) => open_at_microsoft(transport, &url, 0, None)?.0,
            (waiting, true) => {
                drop(waiting);
                open_at_microsoft(transport, &url, from, current.as_deref())?.0
            }
        };
        if !opened.resumed {
            // A fresh start: remember which version this part belongs to.
            let _ = match &opened.tag {
                Some(tag) => fs::write(&part_tag, tag),
                None => fs::remove_file(&part_tag),
            };
        }
        Ok(opened)
    };
    let (size, sha256) = download(
        &mut open,
        &|size, _| same_version && size == total,
        &part,
        &file_name,
        cancel,
        progress,
    )?;

    if size != total {
        if size > total {
            let _ = fs::remove_file(&part);
            let _ = fs::remove_file(&part_tag);
        }
        return Err(t!(
            "The download of {file} is incomplete: {done} of {total}. Try again to continue it.",
            file = file_name,
            done = crate::util::fmt_bytes(size),
            total = crate::util::fmt_bytes(total)
        ));
    }
    step(progress, Some(100), t!("Checking that {file} is a Windows installation image", file = file_name));
    let windows = crate::media::inspect(&part).is_some_and(|info| info.family.is_windows() && !info.arm);
    if !windows {
        let _ = fs::remove_file(&part);
        let _ = fs::remove_file(&part_tag);
        return Err(t!("What Microsoft's server sent as {file} is not a Windows installation image for this kind of PC. It was deleted; nothing was kept.", file = file_name));
    }
    fs::write(&record, format!("{}  {file_name}\n", verify::hex(&sha256)))
        .map_err(|e| t!("Could not write {path}: {error}", path = record.display(), error = e))?;
    fs::rename(&part, &path)
        .map_err(|e| t!("Could not move the verified image into place: {error}", error = e))?;
    let _ = fs::remove_file(&part_tag);
    step(progress, Some(100), t!("{file} was downloaded from Microsoft", file = file_name));
    Ok(fetched(&sha256, false))
}

/// Microsoft's download pages for Windows. Each lists, under "Verify your
/// download", the SHA-256 of every image it offers.
const CHECKSUM_PAGES: [(&str, &str); 2] = [
    ("Windows 11", "https://www.microsoft.com/en-us/software-download/windows11"),
    ("Windows 10", "https://www.microsoft.com/en-us/software-download/windows10ISO"),
];

/// The checksums on one of Microsoft's download pages: the rows of a table
/// that say what an image is ("French 64-bit") and give its SHA-256.
pub fn published_checksums(page: &[u8]) -> Vec<(String, [u8; 32])> {
    let page = String::from_utf8_lossy(page);
    // The text of every table cell, without the markup inside it.
    let cells: Vec<String> = page
        .split("<td")
        .skip(1)
        .map(|cell| {
            let inner = cell.split_once('>').map_or("", |(_, rest)| rest);
            let inner = inner.split("</td").next().unwrap_or_default();
            let mut text = String::new();
            let mut markup = false;
            for c in inner.chars().take(400) {
                match c {
                    '<' => markup = true,
                    '>' => markup = false,
                    c if !markup => text.push(c),
                    _ => {}
                }
            }
            text.split_whitespace().collect::<Vec<_>>().join(" ")
        })
        .collect();
    cells
        .windows(2)
        .filter_map(|pair| {
            let sha256 = verify::unhex(&pair[1])?;
            let label = &pair[0];
            // Shown to the user, so nothing but plain words.
            let plain = !label.is_empty()
                && label.len() <= 60
                && label.chars().all(|c| c.is_ascii_alphanumeric() || " -().,".contains(c));
            plain.then(|| (label.clone(), sha256))
        })
        .collect()
}

/// What comparing a file with Microsoft's published checksums gave.
#[derive(Clone, Debug, PartialEq)]
pub struct Checked {
    pub file_name: String,
    pub size: u64,
    pub sha256: String,
    /// What Microsoft publishes this very checksum for, such as
    /// ("Windows 11", "French 64-bit"). `None` if for nothing.
    pub matched: Option<(String, String)>,
    /// How many checksums Microsoft publishes at the moment.
    pub published: usize,
}

/// Compares the image at `path` with the checksums Microsoft publishes for
/// the Windows 11 and Windows 10 images on its download pages.
///
/// A match proves the file is, bit for bit, one that Microsoft offers
/// today. No match proves little by itself: Microsoft only lists the
/// current release, and no evaluation images.
pub fn check_windows_image(
    transport: &dyn Transport,
    path: &Path,
    cancel: &CancelFlag,
    progress: &mut dyn FnMut(Step),
) -> Result<Checked, String> {
    let file_name = path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
    let mut file = fs::File::open(path).map_err(|e| t!("Could not read {path}: {error}", path = path.display(), error = e))?;
    let size = file.metadata().map(|m| m.len()).unwrap_or(0);

    step(progress, None, t!("Getting the checksums Microsoft publishes"));
    let mut published = Vec::new();
    let mut failure = None;
    for (product, url) in CHECKSUM_PAGES {
        if cancel.is_cancelled() {
            return Err(CANCELLED.to_owned());
        }
        let page = open_at_microsoft(transport, url, 0, None).and_then(|(opened, _)| whole(opened, url, LISTING_LIMIT));
        match page {
            Ok(page) => published.extend(published_checksums(&page).into_iter().map(|(edition, sha256)| (product, edition, sha256))),
            Err(e) => failure = Some(e),
        }
    }
    if published.is_empty() {
        return Err(match failure {
            Some(reason) => t!("Microsoft's checksums could not be fetched. {reason}", reason = reason),
            None => t!("Microsoft's download pages no longer list checksums where this application looks for them.").to_owned(),
        });
    }

    let mut hasher = Sha256::new();
    hash_prefix(&mut file, size, &mut hasher, cancel, |done| {
        step(progress, percent(done, size), t!("Computing the checksum of {file}", file = file_name));
    })?;
    let found = digest(hasher);
    let matched = published
        .iter()
        .find(|(_, _, sha256)| *sha256 == found)
        .map(|(product, edition, _)| ((*product).to_owned(), edition.clone()));
    Ok(Checked {
        file_name,
        size,
        sha256: verify::hex(&found),
        matched,
        published: published.len(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::collections::HashMap;

    const SUMS: &[u8] = include_bytes!("fixtures/debian-SHA256SUMS");
    const SIG: &[u8] = include_bytes!("fixtures/debian-SHA256SUMS.sign");
    const NOW: i64 = 1_796_860_800;
    const IMAGE: &str = "debian-13.8.0-amd64-netinst.iso";

    fn debian() -> &'static Signed {
        match &source("debian").unwrap().origin {
            Origin::Signed(signed) => signed,
            Origin::Microsoft(_) => unreachable!(),
        }
    }

    /// Serves files from memory and records what was asked for.
    #[derive(Default)]
    struct Fake {
        files: HashMap<String, Vec<u8>>,
        /// Addresses that send the caller elsewhere.
        moved: HashMap<String, String>,
        /// The entity tags of files.
        tags: HashMap<String, String>,
        asked: RefCell<Vec<(String, u64)>>,
        ranges: bool,
        /// Cut the body of images short after this many bytes.
        cut: Option<usize>,
    }

    impl Fake {
        fn debian(image: &[u8]) -> Self {
            let base = debian().base;
            let mut files = HashMap::new();
            files.insert(format!("{base}SHA256SUMS"), SUMS.to_vec());
            files.insert(format!("{base}SHA256SUMS.sign"), SIG.to_vec());
            files.insert(format!("{base}{IMAGE}"), image.to_vec());
            Self {
                files,
                ..Self::default()
            }
        }

        fn serve(&self, url: &str, from: u64, tag: Option<&str>) -> Result<Opened, String> {
            self.asked.borrow_mut().push((url.to_owned(), from));
            let data = self.files.get(url).ok_or_else(|| format!("404 {url}"))?;
            let current = self.tags.get(url).cloned();
            let resumed = self.ranges
                && from > 0
                && (from as usize) < data.len()
                && tag.is_none_or(|tag| Some(tag) == current.as_deref());
            let start = if resumed { from as usize } else { 0 };
            let mut body = data[start..].to_vec();
            let is_image = url.to_ascii_lowercase().ends_with(".iso");
            let body: Box<dyn Read> = match (self.cut, is_image) {
                (Some(cut), true) => {
                    body.truncate(cut);
                    Box::new(Failing(std::io::Cursor::new(body)))
                }
                _ => Box::new(std::io::Cursor::new(body)),
            };
            Ok(Opened {
                total: Some(data.len() as u64),
                resumed,
                tag: current,
                body,
            })
        }
    }

    struct Failing(std::io::Cursor<Vec<u8>>);

    impl Read for Failing {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            match self.0.read(buf)? {
                0 => Err(std::io::Error::other("connection lost")),
                n => Ok(n),
            }
        }
    }

    impl Transport for Fake {
        fn open(&self, url: &str, from: u64) -> Result<Opened, String> {
            self.serve(url, from, None)
        }

        fn hop(&self, url: &str, from: u64, tag: Option<&str>) -> Result<Hop, String> {
            if let Some(next) = self.moved.get(url) {
                self.asked.borrow_mut().push((url.to_owned(), from));
                return Ok(Hop::Elsewhere(next.clone()));
            }
            self.serve(url, from, tag).map(Hop::Body)
        }
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("superv-fetch-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn get(fake: &Fake, source: &ImageSource, dir: &Path) -> Result<Fetched, String> {
        fetch_image(fake, source, "en-us", dir, &CancelFlag::default(), &mut |_| {}, NOW)
    }

    fn run(fake: &Fake, dir: &Path) -> Result<Fetched, String> {
        get(fake, source("debian").unwrap(), dir)
    }

    fn signer(fetched: &Fetched) -> &Signer {
        match &fetched.vouched {
            Vouched::Signature(signer) => signer,
            other => panic!("not vouched for by a signature: {other:?}"),
        }
    }

    fn files_in(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    static TEST_KEYS: [(&str, &PinnedKey); 1] = [("", &verify::TEST)];
    static TEST_RELEASE_KEYS: [(&str, &PinnedKey); 1] = [("3", &verify::TEST)];

    /// A source signed by the throwaway test key, with an "image" whose
    /// checksum really is in its signed list.
    static PRETEND: ImageSource = ImageSource {
        id: "test",
        title: "Test",
        approx_size: 0,
        origin: Origin::Signed(Signed {
            base: "https://example.invalid/images/",
            newest: None,
            keys: &TEST_KEYS,
            proof: Proof::List { sums: "SHA256SUMS", signature: "SHA256SUMS.gpg" },
            prefix: "test-",
            suffix: "-image.iso",
        }),
    };
    const PRETEND_IMAGE: &[u8] = include_bytes!("fixtures/test-image.bin");

    fn pretend(image: &[u8]) -> Fake {
        let mut files = HashMap::new();
        let base = "https://example.invalid/images/";
        files.insert(format!("{base}SHA256SUMS"), include_bytes!("fixtures/test-SHA256SUMS").to_vec());
        files.insert(format!("{base}SHA256SUMS.gpg"), include_bytes!("fixtures/test-SHA256SUMS.gpg").to_vec());
        files.insert(format!("{base}test-1.10-image.iso"), image.to_vec());
        Fake {
            files,
            ..Fake::default()
        }
    }

    #[test]
    fn a_matching_image_is_kept_under_its_real_name() {
        let dir = scratch("good");
        let fake = pretend(PRETEND_IMAGE);
        let mut steps = Vec::new();
        let fetched = fetch_image(&fake, &PRETEND, "", &dir, &CancelFlag::default(), &mut |s| steps.push(s), NOW).unwrap();
        assert_eq!(fetched.file_name, "test-1.10-image.iso");
        assert_eq!(fetched.path, dir.join("test-1.10-image.iso"));
        assert_eq!(fetched.size, PRETEND_IMAGE.len() as u64);
        assert!(!fetched.reused);
        assert!(signer(&fetched).name.contains("Test image signing key"));
        assert_eq!(fs::read(&fetched.path).unwrap(), PRETEND_IMAGE);
        assert!(!dir.join("test-1.10-image.iso.part").exists());
        assert_eq!(steps.last().unwrap().message, "test-1.10-image.iso is genuine");
        assert!(steps.iter().any(|s| s.message.starts_with("Checking the signature")));

        // The next time, the copy on disk is checked and used; the image is
        // not requested again.
        fake.asked.borrow_mut().clear();
        let again = get(&fake, &PRETEND, &dir).unwrap();
        assert!(again.reused);
        assert_eq!(fake.asked.borrow().len(), 2);

        // If that copy is changed behind our back, it is replaced.
        fs::write(&fetched.path, b"changed").unwrap();
        let third = get(&fake, &PRETEND, &dir).unwrap();
        assert!(!third.reused);
        assert_eq!(fs::read(&third.path).unwrap(), PRETEND_IMAGE);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_download_continued_after_an_interruption_still_verifies() {
        let dir = scratch("resume-good");
        let mut fake = pretend(PRETEND_IMAGE);
        fake.cut = Some(20_000);
        assert!(get(&fake, &PRETEND, &dir).is_err());
        assert!(!dir.join("test-1.10-image.iso").exists());
        fake.cut = None;
        fake.ranges = true;
        let fetched = get(&fake, &PRETEND, &dir).unwrap();
        assert_eq!(fake.asked.borrow().last().unwrap().1, 20_000);
        assert_eq!(fs::read(&fetched.path).unwrap(), PRETEND_IMAGE);

        // A server that ignores the range starts over; that works as well.
        fs::remove_file(&fetched.path).unwrap();
        fs::write(dir.join("test-1.10-image.iso.part"), &PRETEND_IMAGE[..5000]).unwrap();
        fake.ranges = false;
        let fetched = get(&fake, &PRETEND, &dir).unwrap();
        assert_eq!(fs::read(&fetched.path).unwrap(), PRETEND_IMAGE);

        // A part that is already the whole image is not asked for again.
        fs::rename(&fetched.path, dir.join("test-1.10-image.iso.part")).unwrap();
        fake.asked.borrow_mut().clear();
        let fetched = get(&fake, &PRETEND, &dir).unwrap();
        assert!(fake.asked.borrow().iter().all(|(url, _)| !url.ends_with(".iso")));
        assert_eq!(fs::read(&fetched.path).unwrap(), PRETEND_IMAGE);

        // A part file that was tampered with makes the result wrong, so
        // everything is thrown away.
        fs::remove_file(&fetched.path).unwrap();
        fs::write(dir.join("test-1.10-image.iso.part"), vec![7u8; 5000]).unwrap();
        fake.ranges = true;
        let error = get(&fake, &PRETEND, &dir).unwrap_err();
        assert!(error.contains("does not match"), "{error}");
        assert!(fs::read_dir(&dir).unwrap().next().is_none());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn an_image_that_does_not_match_is_deleted() {
        let dir = scratch("mismatch");
        let fake = Fake::debian(b"this is not the Debian installer");
        let error = run(&fake, &dir).unwrap_err();
        assert!(error.contains("does not match the checksum signed by Debian"), "{error}");
        // Neither the image nor its part file is left behind.
        assert!(fs::read_dir(&dir).unwrap().next().is_none());
        // The checksum list and the signature came first, the image last.
        let asked = fake.asked.borrow();
        assert!(asked[0].0.ends_with("/SHA256SUMS"));
        assert!(asked[1].0.ends_with("/SHA256SUMS.sign"));
        assert!(asked[2].0.ends_with(IMAGE));
        assert!(asked.iter().all(|(url, _)| url.starts_with("https://")));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn nothing_is_downloaded_when_the_signature_is_bad() {
        let dir = scratch("badsig");
        let mut fake = Fake::debian(b"image");
        let base = debian().base;
        // The list is changed to name the attacker's image.
        let mut sums = SUMS.to_vec();
        sums[0] = if sums[0] == b'0' { b'1' } else { b'0' };
        fake.files.insert(format!("{base}SHA256SUMS"), sums);
        let error = run(&fake, &dir).unwrap_err();
        assert!(error.contains("not signed by the Debian key"), "{error}");
        assert_eq!(fake.asked.borrow().len(), 2, "the image must not be requested");
        assert!(fs::read_dir(&dir).unwrap().next().is_none());

        // A missing signature is just as fatal.
        let mut fake = Fake::debian(b"image");
        fake.files.remove(&format!("{base}SHA256SUMS.sign"));
        assert!(run(&fake, &dir).is_err());
        assert!(fs::read_dir(&dir).unwrap().next().is_none());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_tampered_copy_on_disk_is_not_reused() {
        let dir = scratch("stale");
        fs::write(dir.join(IMAGE), b"planted earlier").unwrap();
        let fake = Fake::debian(b"still not the real installer");
        let error = run(&fake, &dir).unwrap_err();
        assert!(error.contains("does not match"), "{error}");
        assert!(!dir.join(IMAGE).exists(), "the planted file must be gone");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn an_interrupted_download_keeps_only_a_part_file_and_continues() {
        let dir = scratch("resume");
        let image: Vec<u8> = (0..300_000u32).map(|i| (i % 251) as u8).collect();
        let mut fake = Fake::debian(&image);
        fake.cut = Some(100_000);
        let error = run(&fake, &dir).unwrap_err();
        assert!(error.contains("interrupted"), "{error}");
        assert!(!dir.join(IMAGE).exists());
        let part = dir.join(format!("{IMAGE}.part"));
        assert_eq!(fs::metadata(&part).unwrap().len(), 100_000);

        // The second attempt asks for the rest only. (The content is not
        // the real Debian image, so it is still refused in the end, and
        // then the part file goes too.)
        fake.cut = None;
        fake.ranges = true;
        fake.asked.borrow_mut().clear();
        let error = run(&fake, &dir).unwrap_err();
        assert!(error.contains("does not match"), "{error}");
        assert_eq!(fake.asked.borrow()[2], (format!("{}{IMAGE}", debian().base), 100_000));
        assert!(fs::read_dir(&dir).unwrap().next().is_none());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn cancelling_stops_before_the_image() {
        let dir = scratch("cancel");
        let fake = Fake::debian(b"image");
        let cancel = CancelFlag::default();
        cancel.cancel();
        let error = fetch_image(&fake, source("debian").unwrap(), "", &dir, &cancel, &mut |_| {}, NOW).unwrap_err();
        assert_eq!(error, CANCELLED);
        assert!(fake.asked.borrow().iter().all(|(url, _)| !url.ends_with(".iso")));
        fs::remove_dir_all(&dir).unwrap();
    }

    /// Like Fedora: the newest release that has a key here, a checksum list
    /// whose name has to be looked up, and the signature inside the list.
    static RELEASES: ImageSource = ImageSource {
        id: "test-releases",
        title: "Test Live",
        approx_size: 0,
        origin: Origin::Signed(Signed {
            base: "https://example.invalid/releases/",
            newest: Some("Live/iso/"),
            keys: &TEST_RELEASE_KEYS,
            proof: Proof::SignedList { prefix: "test-live-", suffix: "-CHECKSUM" },
            prefix: "test-live-",
            suffix: ".x86_64.iso",
        }),
    };

    fn releases(image: &[u8]) -> Fake {
        let base = "https://example.invalid/releases/";
        let folder = format!("{base}3/Live/iso/");
        let mut files = HashMap::new();
        // Release 4 exists, but this application has no key for it.
        let index = br#"<a href="../">Parent</a> <a href="2/">2/</a> <a href="3/">3/</a> <a href="4/">4/</a> <a href="test/">test/</a>"#;
        files.insert(base.to_owned(), index.to_vec());
        let listing = br#"<a href="/releases/3/Live/">Parent</a> <a href="test-live-3-1.10-CHECKSUM">list</a> <a href="test-live-3-1.10.x86_64.iso">image</a>"#;
        files.insert(folder.clone(), listing.to_vec());
        files.insert(format!("{folder}test-live-3-1.10-CHECKSUM"), include_bytes!("fixtures/test-CHECKSUM").to_vec());
        files.insert(format!("{folder}test-live-3-1.10.x86_64.iso"), image.to_vec());
        Fake {
            files,
            ..Fake::default()
        }
    }

    #[test]
    fn the_newest_release_with_a_known_key_is_found_and_its_inline_signature_checked() {
        let dir = scratch("releases");
        let fake = releases(PRETEND_IMAGE);
        let fetched = get(&fake, &RELEASES, &dir).unwrap();
        assert_eq!(fetched.file_name, "test-live-3-1.10.x86_64.iso");
        assert_eq!(fs::read(&fetched.path).unwrap(), PRETEND_IMAGE);
        assert!(signer(&fetched).name.contains("Test image signing key"));
        let asked: Vec<String> = fake.asked.borrow().iter().map(|(url, _)| url.clone()).collect();
        assert_eq!(
            asked,
            [
                "https://example.invalid/releases/",
                "https://example.invalid/releases/3/Live/iso/",
                "https://example.invalid/releases/3/Live/iso/test-live-3-1.10-CHECKSUM",
                "https://example.invalid/releases/3/Live/iso/test-live-3-1.10.x86_64.iso",
            ]
        );

        // Text added around the signed part of the list counts for nothing:
        // the image named there is not even asked for.
        let dir = scratch("releases-padded");
        let mut fake = releases(PRETEND_IMAGE);
        let list = "https://example.invalid/releases/3/Live/iso/test-live-3-1.10-CHECKSUM";
        let mut padded = format!("SHA256 (test-live-3-9.9.x86_64.iso) = {}\n", "0".repeat(64)).into_bytes();
        padded.extend_from_slice(include_bytes!("fixtures/test-CHECKSUM"));
        fake.files.insert(list.to_owned(), padded);
        match get(&fake, &RELEASES, &dir) {
            Ok(fetched) => assert_eq!(fetched.file_name, "test-live-3-1.10.x86_64.iso"),
            Err(error) => assert!(error.contains("signed document"), "{error}"),
        }
        assert!(fake.asked.borrow().iter().all(|(url, _)| !url.contains("9.9")));

        // A list that was changed inside is refused before any image.
        let dir = scratch("releases-changed");
        let mut fake = releases(PRETEND_IMAGE);
        let changed = String::from_utf8_lossy(include_bytes!("fixtures/test-CHECKSUM")).replace("3-1.10.x86_64", "3-1.11.x86_64");
        fake.files.insert(list.to_owned(), changed.into_bytes());
        let error = get(&fake, &RELEASES, &dir).unwrap_err();
        assert!(error.contains("not signed by the Test key"), "{error}");
        assert!(fake.asked.borrow().iter().all(|(url, _)| !url.ends_with(".iso")));
        assert!(fs::read_dir(&dir).unwrap().next().is_none());

        // With no release that has a key, nothing further is asked for.
        let mut fake = releases(PRETEND_IMAGE);
        fake.files.insert("https://example.invalid/releases/".to_owned(), br#"<a href="4/">4/</a> <a href="5/">5/</a>"#.to_vec());
        let error = get(&fake, &RELEASES, &dir).unwrap_err();
        assert!(error.contains("no release that this version of the application can verify"), "{error}");
        assert_eq!(fake.asked.borrow().len(), 1);
        for dir in ["releases", "releases-padded", "releases-changed"] {
            let _ = fs::remove_dir_all(scratch(dir));
        }
    }

    /// Like Arch Linux: the signature is one of the image itself.
    static SIGNED_IMAGE: ImageSource = ImageSource {
        id: "test-signed-image",
        title: "Test",
        approx_size: 0,
        origin: Origin::Signed(Signed {
            base: "https://example.invalid/latest/",
            newest: None,
            keys: &TEST_KEYS,
            proof: Proof::Image { names: "sums.txt" },
            prefix: "test-",
            suffix: "-image.iso",
        }),
    };

    fn signed_image(image: &[u8]) -> Fake {
        let base = "https://example.invalid/latest/";
        let mut files = HashMap::new();
        files.insert(format!("{base}sums.txt"), include_bytes!("fixtures/test-SHA256SUMS").to_vec());
        files.insert(format!("{base}test-1.10-image.iso.sig"), include_bytes!("fixtures/test-image.bin.sig").to_vec());
        files.insert(format!("{base}test-1.10-image.iso"), image.to_vec());
        Fake {
            files,
            ..Fake::default()
        }
    }

    #[test]
    fn an_image_with_its_own_signature_is_checked_against_it() {
        let dir = scratch("signed-image");
        let fake = signed_image(PRETEND_IMAGE);
        let mut steps = Vec::new();
        let fetched = fetch_image(&fake, &SIGNED_IMAGE, "", &dir, &CancelFlag::default(), &mut |s| steps.push(s), NOW).unwrap();
        assert_eq!(fs::read(&fetched.path).unwrap(), PRETEND_IMAGE);
        assert!(signer(&fetched).name.contains("Test image signing key"));
        assert!(steps.iter().any(|s| s.message == "Checking the signature of Test on test-1.10-image.iso" && s.percent == Some(100)));
        // The signature is fetched before the image.
        let asked = fake.asked.borrow();
        assert!(asked[1].0.ends_with(".iso.sig") && asked[2].0.ends_with(".iso"));
        drop(asked);

        // The copy on disk is checked against the signature again.
        fake.asked.borrow_mut().clear();
        assert!(get(&fake, &SIGNED_IMAGE, &dir).unwrap().reused);
        assert!(fake.asked.borrow().iter().all(|(url, _)| !url.ends_with(".iso")));
        // One changed byte, and it is downloaded afresh.
        let mut changed = PRETEND_IMAGE.to_vec();
        changed[1000] ^= 1;
        fs::write(&fetched.path, &changed).unwrap();
        assert!(!get(&fake, &SIGNED_IMAGE, &dir).unwrap().reused);
        assert_eq!(fs::read(&fetched.path).unwrap(), PRETEND_IMAGE);
        fs::remove_dir_all(&dir).unwrap();

        // An image the signature does not fit is deleted, whatever the
        // unsigned list of names says about it.
        let dir = scratch("signed-image-bad");
        let mut fake = signed_image(&changed);
        let error = get(&fake, &SIGNED_IMAGE, &dir).unwrap_err();
        assert!(error.contains("is not signed by the Test key") && error.contains("nothing was kept"), "{error}");
        assert!(fs::read_dir(&dir).unwrap().next().is_none());
        use sha2::Digest;
        let list = format!("{}  test-1.10-image.iso\n", verify::hex(&sha2::Sha256::digest(&changed)));
        fake.files.insert("https://example.invalid/latest/sums.txt".to_owned(), list.into_bytes());
        assert!(get(&fake, &SIGNED_IMAGE, &dir).is_err());
        assert!(fs::read_dir(&dir).unwrap().next().is_none());

        // The other way round: a list that is wrong about a genuine image
        // does not matter, because the signature decides.
        let list = format!("{}  test-1.10-image.iso\n", "0".repeat(64));
        fake.files.insert("https://example.invalid/latest/sums.txt".to_owned(), list.into_bytes());
        fake.files.insert("https://example.invalid/latest/test-1.10-image.iso".to_owned(), PRETEND_IMAGE.to_vec());
        assert!(get(&fake, &SIGNED_IMAGE, &dir).is_ok());

        // Without its signature there is no download at all.
        fake.files.remove("https://example.invalid/latest/test-1.10-image.iso.sig");
        fake.asked.borrow_mut().clear();
        assert!(get(&fake, &SIGNED_IMAGE, &dir).is_err());
        assert!(fake.asked.borrow().iter().all(|(url, _)| !url.ends_with(".iso")));
        fs::remove_dir_all(&dir).unwrap();
    }

    const LINK: &str = "https://go.microsoft.com/fwlink/p/?LinkID=2195280&clcid=0x409&culture=en-us&country=US";
    const SHORT: &str = "https://aka.ms/server-eval";
    const FILE: &str = "https://software-static.download.prss.microsoft.com/sg/download/888/SERVER_EVAL_x64FRE_en-us.iso";
    const FILE_NAME: &str = "SERVER_EVAL_x64FRE_en-us.iso";

    fn windows_disc(filler: u8) -> Vec<u8> {
        let payload = vec![filler; 200_000];
        crate::media::build_iso("SSS_X64FREE_EN-US_DV9", &[("setup.exe", payload.as_slice())], 1_700_000_000).unwrap()
    }

    /// Microsoft's link, passed on twice before it reaches the file.
    fn microsoft(image: &[u8]) -> Fake {
        let mut fake = Fake::default();
        fake.moved.insert(LINK.to_owned(), SHORT.to_owned());
        fake.moved.insert(SHORT.to_owned(), FILE.to_owned());
        fake.files.insert(FILE.to_owned(), image.to_vec());
        fake.tags.insert(FILE.to_owned(), "\"0xAAAA\"".to_owned());
        fake
    }

    fn server_2022() -> &'static ImageSource {
        source("windows-server-2022").unwrap()
    }

    #[test]
    fn a_windows_image_comes_from_microsoft_and_nowhere_else() {
        let dir = scratch("microsoft");
        let disc = windows_disc(1);
        let fake = microsoft(&disc);
        let mut steps = Vec::new();
        let fetched = fetch_image(&fake, server_2022(), "en-us", &dir, &CancelFlag::default(), &mut |s| steps.push(s), NOW).unwrap();
        assert_eq!(fetched.file_name, FILE_NAME);
        assert_eq!(fetched.size, disc.len() as u64);
        assert_eq!(fs::read(&fetched.path).unwrap(), disc);
        // Nothing claims a signature: only where the file came from.
        assert_eq!(fetched.vouched, Vouched::Microsoft { host: "software-static.download.prss.microsoft.com".into() });
        assert_eq!(steps.last().unwrap().message, format!("{FILE_NAME} was downloaded from Microsoft"));
        assert!(steps.iter().all(|s| !s.message.contains("genuine")));
        // Its checksum is recorded beside it, and no part is left.
        assert_eq!(files_in(&dir), [FILE_NAME.to_owned(), format!("{FILE_NAME}.sha256")]);
        let record = fs::read_to_string(dir.join(format!("{FILE_NAME}.sha256"))).unwrap();
        assert_eq!(record, format!("{}  {FILE_NAME}\n", fetched.sha256));
        // Every address on the way was Microsoft's, in order.
        let asked: Vec<String> = fake.asked.borrow().iter().map(|(url, _)| url.clone()).collect();
        assert_eq!(asked, [LINK, SHORT, FILE]);

        // The copy is used again while it matches its record...
        let again = get(&fake, server_2022(), &dir).unwrap();
        assert!(again.reused);
        assert_eq!(again.sha256, fetched.sha256);
        // ...and replaced when it no longer does,
        let mut changed = disc.clone();
        changed[100_000] ^= 1;
        fs::write(&fetched.path, &changed).unwrap();
        assert!(!get(&fake, server_2022(), &dir).unwrap().reused);
        assert_eq!(fs::read(&fetched.path).unwrap(), disc);
        // or when nothing says where it came from.
        fs::remove_file(dir.join(format!("{FILE_NAME}.sha256"))).unwrap();
        assert!(!get(&fake, server_2022(), &dir).unwrap().reused);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_link_that_leaves_microsoft_is_not_followed() {
        let dir = scratch("microsoft-away");
        let disc = windows_disc(1);
        for elsewhere in [
            "https://downloads.example.com/SERVER_EVAL_x64FRE_en-us.iso",
            "https://microsoft.com.example.com/SERVER_EVAL_x64FRE_en-us.iso",
            "https://software-static.download.prss.microsoft.com.example.net/SERVER_EVAL_x64FRE_en-us.iso",
            "https://go.microsoft.com@example.com/SERVER_EVAL_x64FRE_en-us.iso",
            "https://notmicrosoft.com/SERVER_EVAL_x64FRE_en-us.iso",
            "http://download.microsoft.com/SERVER_EVAL_x64FRE_en-us.iso",
        ] {
            let mut fake = microsoft(&disc);
            fake.moved.insert(SHORT.to_owned(), elsewhere.to_owned());
            fake.files.insert(elsewhere.to_owned(), disc.clone());
            let error = get(&fake, server_2022(), &dir).unwrap_err();
            assert!(error.contains("leads away from Microsoft's own servers"), "{elsewhere}: {error}");
            // The other server was never contacted.
            assert!(fake.asked.borrow().iter().all(|(url, _)| url != elsewhere), "{elsewhere}");
            assert!(fs::read_dir(&dir).unwrap().next().is_none());
        }
        // A link that goes round in circles ends, too.
        let mut fake = microsoft(&disc);
        fake.moved.insert(SHORT.to_owned(), LINK.to_owned());
        assert!(get(&fake, server_2022(), &dir).unwrap_err().contains("too many times"));

        assert_eq!(microsoft_address("https://go.microsoft.com/fwlink/?linkid=1").as_deref(), Some("go.microsoft.com"));
        assert_eq!(microsoft_address("https://AKA.MS/x").as_deref(), Some("aka.ms"));
        assert_eq!(microsoft_address("https://download.microsoft.com:8443/x"), None);
        assert_eq!(microsoft_address("https://aka.ms.example.com/x"), None);
        assert_eq!(microsoft_address("https://example.com/?next=https://go.microsoft.com/"), None);
        assert_eq!(microsoft_address("ftp://go.microsoft.com/x"), None);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn what_microsoft_sends_has_to_be_the_windows_image_that_was_asked_for() {
        let dir = scratch("microsoft-wrong");
        // An error page, or anything else that is not a Windows disc.
        let fake = microsoft(b"<html>We are sorry, the page you requested cannot be found.</html>");
        let error = get(&fake, server_2022(), &dir).unwrap_err();
        assert!(error.contains("is not a Windows installation image"), "{error}");
        assert!(fs::read_dir(&dir).unwrap().next().is_none());
        let other = crate::media::build_iso("Ubuntu 26.04 LTS amd64", &[("a", b"b".as_slice())], 1_700_000_000).unwrap();
        assert!(get(&microsoft(&other), server_2022(), &dir).is_err());
        let arm = crate::media::build_iso("SSS_A64FREE_EN-US_DV9", &[("a", b"b".as_slice())], 1_700_000_000).unwrap();
        assert!(get(&microsoft(&arm), server_2022(), &dir).is_err());
        assert!(fs::read_dir(&dir).unwrap().next().is_none());

        // Another language than the one asked for (Microsoft's links fall
        // back to English), or something that is no image by its name.
        let disc = windows_disc(1);
        let fake = microsoft(&disc);
        let error = fetch_image(&fake, server_2022(), "fr-fr", &dir, &CancelFlag::default(), &mut |_| {}, NOW).unwrap_err();
        assert!(error.contains("404"), "the French link is another address: {error}");
        let mut fake = microsoft(&disc);
        let french = server_2022().microsoft().unwrap().link("fr-fr").unwrap();
        fake.moved.insert(french, FILE.to_owned());
        let error = fetch_image(&fake, server_2022(), "fr-fr", &dir, &CancelFlag::default(), &mut |_| {}, NOW).unwrap_err();
        assert!(error.contains("is not the fr-fr image that was asked for"), "{error}");
        let mut fake = microsoft(&disc);
        fake.moved.insert(SHORT.to_owned(), "https://www.microsoft.com/en-us/evalcenter/".to_owned());
        fake.files.insert("https://www.microsoft.com/en-us/evalcenter/".to_owned(), b"<html>".to_vec());
        let error = get(&fake, server_2022(), &dir).unwrap_err();
        assert!(error.contains("does not lead to an installation image"), "{error}");
        // A language Microsoft does not offer is not asked for at all.
        let fake = microsoft(&disc);
        let error = fetch_image(&fake, server_2022(), "ko-kr", &dir, &CancelFlag::default(), &mut |_| {}, NOW).unwrap_err();
        assert!(error.contains("does not offer"), "{error}");
        assert!(fake.asked.borrow().is_empty());
        assert!(fs::read_dir(&dir).unwrap().next().is_none());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_windows_download_only_continues_the_same_version_of_the_file() {
        let dir = scratch("microsoft-resume");
        let disc = windows_disc(1);
        let mut fake = microsoft(&disc);
        fake.ranges = true;
        fake.cut = Some(150_000);
        let error = get(&fake, server_2022(), &dir).unwrap_err();
        assert!(error.contains("interrupted"), "{error}");
        assert_eq!(files_in(&dir), [format!("{FILE_NAME}.part"), format!("{FILE_NAME}.part.tag")]);

        // The same version: only the rest is asked for.
        fake.cut = None;
        fake.asked.borrow_mut().clear();
        let fetched = get(&fake, server_2022(), &dir).unwrap();
        assert_eq!(fake.asked.borrow().last().unwrap(), &(FILE.to_owned(), 150_000));
        assert_eq!(fs::read(&fetched.path).unwrap(), disc);
        assert_eq!(files_in(&dir), [FILE_NAME.to_owned(), format!("{FILE_NAME}.sha256")]);
        fs::remove_dir_all(&dir).unwrap();

        // Microsoft replaced the file in between: the old part is useless,
        // and gluing the new end onto it would make a broken image that
        // nothing could detect. It starts over instead.
        let dir = scratch("microsoft-replaced");
        fake.cut = Some(150_000);
        assert!(get(&fake, server_2022(), &dir).is_err());
        let newer = windows_disc(2);
        fake.cut = None;
        fake.files.insert(FILE.to_owned(), newer.clone());
        fake.tags.insert(FILE.to_owned(), "\"0xBBBB\"".to_owned());
        fake.asked.borrow_mut().clear();
        let fetched = get(&fake, server_2022(), &dir).unwrap();
        assert!(fake.asked.borrow().iter().all(|(_, from)| *from == 0));
        assert_eq!(fs::read(&fetched.path).unwrap(), newer);
        fs::remove_dir_all(&dir).unwrap();

        // A server that names no version gets no continuation either.
        let dir = scratch("microsoft-untagged");
        fake.tags.clear();
        fake.cut = Some(150_000);
        assert!(get(&fake, server_2022(), &dir).is_err());
        fake.cut = None;
        fake.asked.borrow_mut().clear();
        let fetched = get(&fake, server_2022(), &dir).unwrap();
        assert!(fake.asked.borrow().iter().all(|(_, from)| *from == 0));
        assert_eq!(fs::read(&fetched.path).unwrap(), newer);
        fs::remove_dir_all(&dir).unwrap();

        assert_eq!(dependable_tag("\"0xC5A0AE6F\"").as_deref(), Some("\"0xC5A0AE6F\""));
        assert_eq!(dependable_tag("W/\"weak\""), None);
        assert_eq!(dependable_tag("\"with space\""), None);
        assert_eq!(dependable_tag(""), None);
    }

    fn checksum_page(rows: &[(&str, &[u8])]) -> Vec<u8> {
        use sha2::Digest;
        let mut page = String::from("<html><h2>Verify your download</h2><table class=\"table\"><tbody><tr><th>Country Locale</th><th>Hash Code</th></tr>");
        for (label, image) in rows {
            let sha256 = verify::hex(&sha2::Sha256::digest(image)).to_ascii_uppercase();
            page.push_str(&format!("<tr><td>{label}</td><td>{sha256}</td></tr>"));
        }
        page.push_str("</tbody></table><table><tr><td>Other</td><td>not a checksum</td></tr></table></html>");
        page.into_bytes()
    }

    #[test]
    fn a_windows_image_is_compared_with_the_checksums_microsoft_publishes() {
        let dir = scratch("published");
        let eleven = windows_disc(11);
        let ten = windows_disc(10);
        let mut fake = Fake::default();
        fake.files.insert(CHECKSUM_PAGES[0].1.to_owned(), checksum_page(&[("English 64-bit", b"other"), ("French 64-bit", &eleven)]));
        fake.files.insert(CHECKSUM_PAGES[1].1.to_owned(), checksum_page(&[("French 64-bit", &ten), ("French 32-bit", b"x")]));
        let check = |name: &str, content: &[u8]| {
            let path = dir.join(name);
            fs::write(&path, content).unwrap();
            check_windows_image(&fake, &path, &CancelFlag::default(), &mut |_| {})
        };

        let checked = check("Win11_French_x64.iso", &eleven).unwrap();
        assert_eq!(checked.matched, Some(("Windows 11".to_owned(), "French 64-bit".to_owned())));
        assert_eq!(checked.published, 4);
        assert_eq!(checked.size, eleven.len() as u64);
        assert_eq!(check("Win10.iso", &ten).unwrap().matched, Some(("Windows 10".to_owned(), "French 64-bit".to_owned())));
        // One changed byte, and it is none of them. Its checksum is still told.
        let mut changed = eleven.clone();
        changed[90_000] ^= 1;
        let checked = check("Win11_changed.iso", &changed).unwrap();
        assert_eq!(checked.matched, None);
        assert_eq!(checked.sha256.len(), 64);
        // Only Microsoft's own pages were asked.
        assert!(fake.asked.borrow().iter().all(|(url, _)| url.starts_with("https://www.microsoft.com/")));

        // One page missing: the other still counts. Both missing: an error,
        // not a verdict.
        let mut fake = Fake::default();
        fake.files.insert(CHECKSUM_PAGES[0].1.to_owned(), checksum_page(&[("French 64-bit", &eleven)]));
        let path = dir.join("Win11_French_x64.iso");
        assert!(check_windows_image(&fake, &path, &CancelFlag::default(), &mut |_| {}).unwrap().matched.is_some());
        let error = check_windows_image(&Fake::default(), &path, &CancelFlag::default(), &mut |_| {}).unwrap_err();
        assert!(error.contains("could not be fetched"), "{error}");
        // A page that was redesigned says nothing either way.
        let mut fake = Fake::default();
        fake.files.insert(CHECKSUM_PAGES[0].1.to_owned(), b"<html>New design</html>".to_vec());
        fake.files.insert(CHECKSUM_PAGES[1].1.to_owned(), b"<html>New design</html>".to_vec());
        let error = check_windows_image(&fake, &path, &CancelFlag::default(), &mut |_| {}).unwrap_err();
        assert!(error.contains("no longer list checksums"), "{error}");
        // A page that sends the application off Microsoft's servers is not followed.
        let mut fake = Fake::default();
        fake.moved.insert(CHECKSUM_PAGES[0].1.to_owned(), "https://example.com/hashes".to_owned());
        fake.files.insert("https://example.com/hashes".to_owned(), checksum_page(&[("French 64-bit", &eleven)]));
        assert!(check_windows_image(&fake, &path, &CancelFlag::default(), &mut |_| {}).is_err());
        assert!(fake.asked.borrow().iter().all(|(url, _)| !url.contains("example.com")));
        // A file that is not there.
        assert!(check_windows_image(&fake, &dir.join("missing.iso"), &CancelFlag::default(), &mut |_| {}).is_err());
        fs::remove_dir_all(&dir).unwrap();

        // Cells with markup, odd labels and things that are no checksums.
        let page = br#"<table><tr><td class="a"><p>German  64-bit</p></td><td> 1DFC04F3EC68602B547961A5AFD3758164E0C36A6BF420C564B1B44B375E6070 </td></tr>
            <tr><td><script>alert(1)</script></td><td>1DFC04F3EC68602B547961A5AFD3758164E0C36A6BF420C564B1B44B375E6070</td></tr>
            <tr><td>Short</td><td>1DFC04F3</td></tr></table>"#;
        let rows = published_checksums(page);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].0, "German 64-bit");
        assert_eq!(rows[1].0, "alert(1)");
        assert_eq!(verify::hex(&rows[0].1), "1dfc04f3ec68602b547961a5afd3758164e0c36a6bf420c564b1b44b375e6070");
    }

    #[test]
    fn the_catalog_is_https_only_and_well_formed() {
        for source in CATALOG {
            match &source.origin {
                Origin::Signed(signed) => {
                    assert!(signed.base.starts_with("https://"), "{}", source.id);
                    assert!(signed.base.ends_with('/'), "{}", source.id);
                    assert!(signed.newest.is_none_or(|rest| rest.is_empty() || rest.ends_with('/')), "{}", source.id);
                    assert!(!signed.keys.is_empty(), "{}", source.id);
                    assert_eq!(signed.keys.len(), source.keys().len());
                    match signed.proof {
                        Proof::List { sums, signature } => {
                            assert!(verify::plain_file_name(sums) && verify::plain_file_name(signature));
                        }
                        Proof::SignedList { prefix, suffix } => assert!(!prefix.is_empty() && !suffix.is_empty()),
                        Proof::Image { names } => assert!(verify::plain_file_name(names)),
                    }
                    assert!(signed.suffix.ends_with(".iso"));
                    assert!(source.microsoft().is_none());
                    assert_ne!(source.publisher(), "Microsoft");
                }
                Origin::Microsoft(microsoft) => {
                    assert_eq!(source.publisher(), "Microsoft");
                    assert!(source.keys().is_empty());
                    assert!(source.title.ends_with("(evaluation)"), "{}", source.id);
                    let languages = microsoft.languages();
                    assert!(languages.contains(&"en-us") && languages.contains(&"fr-fr"), "{}", source.id);
                    for language in languages {
                        let link = microsoft.link(language).unwrap_or_else(|| panic!("{} {language}", source.id));
                        assert_eq!(microsoft_address(&link).as_deref(), Some("go.microsoft.com"), "{link}");
                        assert_ne!(language_name(language), "?", "{language}");
                        assert!(crate::media::language_tag(language).is_some(), "{language}");
                    }
                    assert!(microsoft.link("xx-xx").is_none());
                }
            }
            assert_eq!(CATALOG.iter().filter(|other| other.id == source.id).count(), 1, "{}", source.id);
        }
        for id in ["ubuntu-desktop", "arch", "mint", "fedora", "windows-11", "windows-10"] {
            assert!(source(id).is_some(), "{id}");
        }
        // Every major version of Windows Server that Microsoft still offers.
        for version in ["2025", "2022", "2019", "2016", "2012-r2"] {
            assert!(source(&format!("windows-server-{version}")).is_some(), "{version}");
        }
        assert!(source("windows").is_none());

        let server = server_2022().microsoft().unwrap();
        assert_eq!(server.link("fr-fr").unwrap(), "https://go.microsoft.com/fwlink/p/?LinkID=2195280&clcid=0x40c&culture=fr-fr&country=FR");
        assert_eq!(server.best_language("fr-FR"), "fr-fr");
        assert_eq!(server.best_language("fr-CA"), "fr-fr");
        assert_eq!(server.best_language("en-GB"), "en-us");
        assert_eq!(server.best_language("nl-NL"), "en-us");
        assert_eq!(server.best_language(""), "en-us");
        let eleven = source("windows-11").unwrap().microsoft().unwrap();
        assert_eq!(eleven.best_language("en-GB"), "en-gb");
        assert_eq!(eleven.link("de-de").unwrap(), "https://go.microsoft.com/fwlink/?linkid=2382603&clcid=0x409&culture=en-us&country=us");

        // The real transport refuses anything else outright.
        let error = Https::new().open("http://releases.ubuntu.com/26.04/SHA256SUMS", 0).err().unwrap();
        assert!(error.contains("unprotected"), "{error}");
        assert!(Https::new().hop("http://go.microsoft.com/fwlink/?linkid=1", 0, None).is_err());
        assert_eq!(range_total("bytes 100-999/1000"), Some(1000));
        assert_eq!(range_total("bytes 100-999/*"), None);
        assert_eq!(image_name("https://a.microsoft.com/x/y/Some_Image-1.iso?token=1").as_deref(), Some("Some_Image-1.iso"));
        assert_eq!(image_name("https://a.microsoft.com/x/9600.SERVER_EVAL_EN-US.ISO").as_deref(), Some("9600.SERVER_EVAL_EN-US.ISO"));
        assert_eq!(image_name("https://a.microsoft.com/x/setup.exe"), None);
        assert_eq!(image_name("https://a.microsoft.com/x/..%2Fevil.iso"), None);
    }

    #[test]
    fn a_cancel_flag_does_not_take_part_in_comparisons() {
        let (a, b) = (CancelFlag::default(), CancelFlag::default());
        a.cancel();
        assert!(a == b);
        assert!(a.clone().is_cancelled() && !b.is_cancelled());
    }

    /// Where the live tests put what they download: `SUPERV_LIVE_DIR`, or a
    /// folder for temporary files.
    fn live_dir(name: &str) -> PathBuf {
        match std::env::var_os("SUPERV_LIVE_DIR") {
            Some(dir) => {
                let dir = PathBuf::from(dir).join(name);
                fs::create_dir_all(&dir).unwrap();
                dir
            }
            None => scratch(name),
        }
    }

    /// The happy path, end to end over the real network, for one image:
    /// `SUPERV_LIVE_IMAGE` (default "debian", about 800 MB). Run it on
    /// purpose with `cargo test -- --ignored live_download`.
    #[test]
    #[ignore = "downloads a real installation image"]
    fn live_download_of_a_verified_image() {
        let id = std::env::var("SUPERV_LIVE_IMAGE").unwrap_or_else(|_| "debian".to_owned());
        let source = source(&id).unwrap();
        let dir = live_dir("live");
        let mut last = String::new();
        let fetched = fetch_image(
            &Https::new(),
            source,
            "en-us",
            &dir,
            &CancelFlag::default(),
            &mut |step| {
                // One line per step, not per percent.
                let what: String = step.message.split(':').next().unwrap_or_default().to_owned();
                if what != last {
                    println!("{what}");
                    last = what;
                }
            },
            crate::util::now_unix(),
        )
        .unwrap();
        println!("{} ({} bytes, sha256 {}) {:?}", fetched.file_name, fetched.size, fetched.sha256, fetched.vouched);
        assert!(fetched.path.exists());
        assert!(fetched.size > 100 * crate::util::MB);
        // A second run reuses the checked copy without downloading it again.
        let again = fetch_image(&Https::new(), source, "en-us", &dir, &CancelFlag::default(), &mut |_| {}, crate::util::now_unix()).unwrap();
        assert!(again.reused);
        assert_eq!(again.sha256, fetched.sha256);
        fs::remove_dir_all(&dir).unwrap();
    }

    /// What every project signs, over the real network, short of the images
    /// themselves: a few kilobytes each. Run with
    /// `cargo test -- --ignored live_lists`.
    #[test]
    #[ignore = "talks to the real download servers"]
    fn live_lists_are_signed_and_name_an_image() {
        let https = Https::new();
        for source in CATALOG {
            let Origin::Signed(signed) = &source.origin else { continue };
            let found = find_signed(&https, source, signed, &CancelFlag::default(), &mut |_| {}, crate::util::now_unix())
                .unwrap_or_else(|e| panic!("{}: {e}", source.id));
            match &found.expected {
                Expected::Checksum(_, signer) => {
                    println!("{}: {}{} — list signed by {}", source.id, found.base, found.file_name, signer.name);
                }
                Expected::Signature(signature, _) => {
                    // The signature can only be checked with the image; that
                    // it is one, and that the image is there, can be seen now.
                    assert!(signature.len() > 60, "{}", source.id);
                    let image = https.open(&format!("{}{}", found.base, found.file_name), 0).unwrap();
                    assert!(image.total.unwrap_or(0) > 500 * crate::util::MB, "{}", source.id);
                    println!("{}: {}{} — signature of the image, {} bytes", source.id, found.base, found.file_name, signature.len());
                }
            }
        }
    }

    /// Every link to Microsoft, in every language: each has to end at an
    /// image of that language on one of Microsoft's servers. Only the
    /// answers' headers are read. Run with
    /// `cargo test -- --ignored live_microsoft_links`.
    #[test]
    #[ignore = "talks to Microsoft's download servers"]
    fn live_microsoft_links_lead_to_the_images() {
        let https = Https::new();
        let mut failures = Vec::new();
        for source in CATALOG {
            let Some(microsoft) = source.microsoft() else { continue };
            for language in microsoft.languages() {
                let link = microsoft.link(language).unwrap();
                let outcome = open_at_microsoft(&https, &link, 0, None).and_then(|(opened, url)| {
                    let name = image_name(&url).ok_or_else(|| format!("no image at {url}"))?;
                    if !name.to_ascii_lowercase().contains(language) {
                        return Err(format!("{name} is not {language}"));
                    }
                    let size = opened.total.unwrap_or(0);
                    if size < 3 * crate::util::GB {
                        return Err(format!("{name} has only {size} bytes"));
                    }
                    Ok((name, size, opened.tag.is_some()))
                });
                match outcome {
                    Ok((name, size, tagged)) => println!("{} {language}: {name}, {size} bytes, tag: {tagged}", source.id),
                    Err(e) => failures.push(format!("{} {language}: {e}", source.id)),
                }
            }
        }
        assert!(failures.is_empty(), "{failures:#?}");
    }

    /// Microsoft's real pages still list checksums where they are looked
    /// for. Run with `cargo test -- --ignored live_microsoft_checksums`.
    #[test]
    #[ignore = "talks to Microsoft's web site"]
    fn live_microsoft_checksums_are_published() {
        let https = Https::new();
        for (product, url) in CHECKSUM_PAGES {
            let (opened, _) = open_at_microsoft(&https, url, 0, None).unwrap();
            let rows = published_checksums(&whole(opened, url, LISTING_LIMIT).unwrap());
            println!("{product}: {} checksums, such as {:?}", rows.len(), rows.first().map(|(label, _)| label));
            assert!(rows.len() >= 20, "{product}");
            assert!(rows.iter().any(|(label, _)| label == "French 64-bit"), "{product}");
        }
    }

    /// The start of a real download from Microsoft, stopped after a few
    /// megabytes and then continued: about 100 MB in all. Run with
    /// `cargo test -- --ignored live_microsoft_start`.
    #[test]
    #[ignore = "downloads part of a real image from Microsoft"]
    fn live_microsoft_start_and_continue() {
        let dir = live_dir("live-microsoft");
        let source = source("windows-server-2022").unwrap();
        let attempt = |stop_after: u64| {
            let cancel = CancelFlag::default();
            let flag = cancel.clone();
            let part = dir.join("SERVER_EVAL_x64FRE_en-us.iso.part");
            let result = fetch_image(
                &Https::new(),
                source,
                "en-us",
                &dir,
                &cancel,
                &mut |_| {
                    if fs::metadata(&part).map(|m| m.len()).unwrap_or(0) >= stop_after {
                        flag.cancel();
                    }
                },
                crate::util::now_unix(),
            );
            assert_eq!(result.unwrap_err(), CANCELLED);
            fs::metadata(&part).unwrap().len()
        };
        let first = attempt(30 * crate::util::MB);
        assert!(first >= 30 * crate::util::MB);
        let tag = fs::read_to_string(dir.join("SERVER_EVAL_x64FRE_en-us.iso.part.tag")).unwrap();
        println!("stopped at {first} bytes of the version {tag}");
        let second = attempt(first + 30 * crate::util::MB);
        println!("continued to {second} bytes");
        assert!(second >= first + 30 * crate::util::MB, "the download was continued, not started over");
        fs::remove_dir_all(&dir).unwrap();
    }
}
