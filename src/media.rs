//! Installation media: recognising what an ISO image installs, and building
//! the small "setup disc" that answers an installer's questions.
//!
//! A setup disc is a second DVD next to the installation image. Windows
//! Setup reads `autounattend.xml` from it; Ubuntu's installer reads
//! `user-data` from a disc labelled `cidata`. Nothing in the installation
//! image itself is changed, so it stays the verified file it was.

use crate::model::{Unattend, UnattendOs};
use base64::Engine;
use std::io::{Read, Seek, SeekFrom};

// ---------------------------------------------------------------------------
// ISO 9660 with Joliet names

const SECTOR: usize = 2048;

fn both16(value: u16) -> [u8; 4] {
    let (le, be) = (value.to_le_bytes(), value.to_be_bytes());
    [le[0], le[1], be[0], be[1]]
}

fn both32(value: u32) -> [u8; 8] {
    let (le, be) = (value.to_le_bytes(), value.to_be_bytes());
    [le[0], le[1], le[2], le[3], be[0], be[1], be[2], be[3]]
}

/// Writes `text` into a fixed field, padded with spaces.
fn put(field: &mut [u8], text: &[u8]) {
    field.fill(b' ');
    let n = text.len().min(field.len());
    field[..n].copy_from_slice(&text[..n]);
}

fn ucs2(text: &str) -> Vec<u8> {
    text.encode_utf16().flat_map(u16::to_be_bytes).collect()
}

/// Like [`put`], for the big-endian UCS-2 fields of a Joliet descriptor.
fn put_ucs2(field: &mut [u8], text: &str) {
    for pair in field.chunks_exact_mut(2) {
        pair.copy_from_slice(&[0, b' ']);
    }
    let encoded = ucs2(text);
    let n = encoded.len().min(field.len() / 2 * 2);
    field[..n].copy_from_slice(&encoded[..n]);
}

/// The characters plain ISO 9660 allows in names and labels.
fn d_chars(text: &str, max: usize) -> String {
    text.chars()
        .map(|c| c.to_ascii_uppercase())
        .map(|c| if c.is_ascii_uppercase() || c.is_ascii_digit() { c } else { '_' })
        .take(max)
        .collect()
}

/// An 8.3 name for readers that do not understand Joliet.
fn short_name(name: &str, taken: &[String]) -> String {
    let (base, ext) = match name.rsplit_once('.') {
        Some((base, ext)) if !base.is_empty() => (base, ext),
        _ => (name, ""),
    };
    let ext = d_chars(ext, 3);
    let mut base = d_chars(base, 8);
    let mut n = 1;
    loop {
        let candidate = format!("{base}.{ext};1");
        if !taken.contains(&candidate) {
            return candidate;
        }
        let tail = n.to_string();
        base.truncate(8 - tail.len().min(7));
        base.push_str(&tail);
        n += 1;
    }
}

/// The seven byte date of a directory record.
fn record_date(time: i64) -> [u8; 7] {
    use chrono::{Datelike, Timelike};
    let t = chrono::DateTime::from_timestamp(time, 0).unwrap_or_default();
    [
        (t.year() - 1900).clamp(0, 255) as u8,
        t.month() as u8,
        t.day() as u8,
        t.hour() as u8,
        t.minute() as u8,
        t.second() as u8,
        0, // UTC
    ]
}

/// The seventeen byte date of a volume descriptor.
fn descriptor_date(time: i64) -> [u8; 17] {
    let t = chrono::DateTime::from_timestamp(time, 0).unwrap_or_default();
    let text = t.format("%Y%m%d%H%M%S00").to_string();
    let mut out = [0u8; 17];
    out[..16].copy_from_slice(&text.as_bytes()[..16]);
    out
}

fn directory_record(extent: u32, size: u32, directory: bool, id: &[u8], date: [u8; 7]) -> Vec<u8> {
    let length = 33 + id.len() + usize::from(id.len() % 2 == 0);
    let mut r = vec![0u8; length];
    r[0] = length as u8;
    r[2..10].copy_from_slice(&both32(extent));
    r[10..18].copy_from_slice(&both32(size));
    r[18..25].copy_from_slice(&date);
    r[25] = if directory { 0x02 } else { 0 };
    r[28..32].copy_from_slice(&both16(1));
    r[32] = id.len() as u8;
    r[33..33 + id.len()].copy_from_slice(id);
    r
}

/// A root directory: itself, its parent (itself again), then the files.
fn root_directory(own: u32, entries: &[(Vec<u8>, u32, u32)], date: [u8; 7]) -> Result<Vec<u8>, String> {
    let mut dir = Vec::with_capacity(SECTOR);
    dir.extend(directory_record(own, SECTOR as u32, true, &[0], date));
    dir.extend(directory_record(own, SECTOR as u32, true, &[1], date));
    let mut sorted: Vec<_> = entries.iter().collect();
    sorted.sort_by(|a, b| a.0.cmp(&b.0));
    for (id, extent, size) in sorted {
        dir.extend(directory_record(*extent, *size, false, id, date));
    }
    if dir.len() > SECTOR {
        return Err("Too many files for a setup disc.".to_owned());
    }
    dir.resize(SECTOR, 0);
    Ok(dir)
}

/// A path table with the root directory as its only entry.
fn path_table(root: u32, big_endian: bool) -> Vec<u8> {
    let mut t = vec![0u8; SECTOR];
    t[0] = 1; // length of the root's (empty) name
    let extent = if big_endian { root.to_be_bytes() } else { root.to_le_bytes() };
    t[2..6].copy_from_slice(&extent);
    let parent = if big_endian { 1u16.to_be_bytes() } else { 1u16.to_le_bytes() };
    t[6..8].copy_from_slice(&parent);
    t
}

const PATH_TABLE_SIZE: u32 = 10;

struct Layout {
    sectors: u32,
    path_l: u32,
    path_m: u32,
    root: u32,
}

fn volume_descriptor(joliet: bool, label: &str, layout: &Layout, time: i64) -> Vec<u8> {
    let mut d = vec![0u8; SECTOR];
    d[0] = if joliet { 2 } else { 1 };
    d[1..6].copy_from_slice(b"CD001");
    d[6] = 1;
    if joliet {
        put_ucs2(&mut d[8..40], "");
        put_ucs2(&mut d[40..72], &label.chars().take(16).collect::<String>());
        d[88..91].copy_from_slice(b"%/E"); // UCS-2 level 3
    } else {
        put(&mut d[8..40], b"");
        put(&mut d[40..72], d_chars(label, 32).as_bytes());
    }
    d[80..88].copy_from_slice(&both32(layout.sectors));
    d[120..124].copy_from_slice(&both16(1));
    d[124..128].copy_from_slice(&both16(1));
    d[128..132].copy_from_slice(&both16(SECTOR as u16));
    d[132..140].copy_from_slice(&both32(PATH_TABLE_SIZE));
    d[140..144].copy_from_slice(&layout.path_l.to_le_bytes());
    d[148..152].copy_from_slice(&layout.path_m.to_be_bytes());
    let root = directory_record(layout.root, SECTOR as u32, true, &[0], record_date(time));
    d[156..190].copy_from_slice(&root);
    if joliet {
        for field in [190..318, 318..446, 446..574, 574..702] {
            put_ucs2(&mut d[field], "");
        }
        put_ucs2(&mut d[702..738], "");
        put_ucs2(&mut d[739..775], "");
        put_ucs2(&mut d[776..812], "");
    } else {
        put(&mut d[190..813], b"");
    }
    let stamp = descriptor_date(time);
    d[813..830].copy_from_slice(&stamp);
    d[830..847].copy_from_slice(&stamp);
    let mut never = [b'0'; 17];
    never[16] = 0;
    d[847..864].copy_from_slice(&never);
    d[864..881].copy_from_slice(&stamp);
    d[881] = 1;
    d
}

/// Builds a small ISO image with the given files in its root folder.
///
/// Names are stored twice: exactly as given (Joliet, which Windows and Linux
/// both read), and as 8.3 names for anything older.
pub fn build_iso(label: &str, files: &[(&str, &[u8])], time: i64) -> Result<Vec<u8>, String> {
    const FIRST_FILE: u32 = 25;
    for (name, _) in files {
        let plain = !name.is_empty()
            && name.len() <= 64
            && name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'));
        if !plain {
            return Err(format!("{name:?} cannot be a file name on a setup disc."));
        }
    }

    let date = record_date(time);
    let mut primary = Vec::new();
    let mut joliet = Vec::new();
    let mut taken = Vec::new();
    let mut next = FIRST_FILE;
    for (name, data) in files {
        let size = u32::try_from(data.len()).map_err(|_| "File too large for a setup disc.".to_owned())?;
        let short = short_name(name, &taken);
        taken.push(short.clone());
        primary.push((short.into_bytes(), next, size));
        joliet.push((ucs2(&format!("{name};1")), next, size));
        next += size.div_ceil(SECTOR as u32).max(1);
    }

    let sectors = next;
    let primary_layout = Layout { sectors, path_l: 19, path_m: 20, root: 23 };
    let joliet_layout = Layout { sectors, path_l: 21, path_m: 22, root: 24 };

    let mut image = vec![0u8; 16 * SECTOR];
    image.extend(volume_descriptor(false, label, &primary_layout, time));
    image.extend(volume_descriptor(true, label, &joliet_layout, time));
    let mut terminator = vec![0u8; SECTOR];
    terminator[0] = 255;
    terminator[1..6].copy_from_slice(b"CD001");
    terminator[6] = 1;
    image.extend(terminator);
    image.extend(path_table(primary_layout.root, false));
    image.extend(path_table(primary_layout.root, true));
    image.extend(path_table(joliet_layout.root, false));
    image.extend(path_table(joliet_layout.root, true));
    image.extend(root_directory(primary_layout.root, &primary, date)?);
    image.extend(root_directory(joliet_layout.root, &joliet, date)?);
    debug_assert_eq!(image.len(), FIRST_FILE as usize * SECTOR);
    for (_, data) in files {
        let start = image.len();
        image.extend_from_slice(data);
        image.resize(start + data.len().div_ceil(SECTOR).max(1) * SECTOR, 0);
    }
    debug_assert_eq!(image.len(), sectors as usize * SECTOR);
    Ok(image)
}

/// Reads the volume label of an ISO image. `None` if it is not one.
pub fn volume_label(mut image: impl Read + Seek) -> Option<String> {
    let mut sector = [0u8; SECTOR];
    for index in 16..32u64 {
        image.seek(SeekFrom::Start(index * SECTOR as u64)).ok()?;
        image.read_exact(&mut sector).ok()?;
        if &sector[1..6] != b"CD001" {
            return None;
        }
        match sector[0] {
            1 => return Some(String::from_utf8_lossy(&sector[40..72]).trim().to_owned()),
            255 => return None,
            _ => {}
        }
    }
    None
}

// ---------------------------------------------------------------------------
// Recognising installation images

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OsFamily {
    Windows,
    WindowsServer,
    UbuntuDesktop,
    UbuntuServer,
    Debian,
    Kali,
    /// Its installation image cannot start with Secure Boot.
    Arch,
    /// Some other Linux distribution.
    Linux,
    Unknown,
}

impl OsFamily {
    pub fn is_windows(self) -> bool {
        matches!(self, Self::Windows | Self::WindowsServer)
    }

    /// Whether the application can answer this installer's questions.
    pub fn unattended(self) -> Option<UnattendKind> {
        match self {
            Self::Windows => Some(UnattendKind::Windows),
            Self::UbuntuDesktop | Self::UbuntuServer => Some(UnattendKind::Ubuntu),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnattendKind {
    Windows,
    Ubuntu,
}

/// What the label of an installation image says about it.
#[derive(Clone, Debug, PartialEq)]
pub struct IsoInfo {
    pub label: String,
    pub family: OsFamily,
    /// The language of a Windows image, such as "en-US".
    pub language: Option<String>,
    /// Made for ARM processors: it will not start on this kind of PC.
    pub arm: bool,
    /// A Windows image with a single edition that installs without a key:
    /// an evaluation image, or one for volume licences.
    pub keyless: bool,
}

/// "EN-US" → "en-US", if `token` looks like a language tag.
pub fn language_tag(token: &str) -> Option<String> {
    let (lang, region) = token.split_once('-')?;
    let ok = (2..=3).contains(&lang.len())
        && lang.chars().all(|c| c.is_ascii_alphabetic())
        && (2..=4).contains(&region.len())
        && region.chars().all(|c| c.is_ascii_alphanumeric());
    ok.then(|| format!("{}-{}", lang.to_ascii_lowercase(), region.to_ascii_uppercase()))
}

pub fn identify(label: &str) -> IsoInfo {
    let upper = label.to_ascii_uppercase();
    let has = |needle: &str| upper.contains(needle);
    let windows = ["X64FRE", "A64FRE", "X86FRE", "X64CHK"].iter().any(|m| has(m));
    let family = if windows {
        // "SSS" is Windows Server; older images put something before it.
        if upper.split('_').any(|part| part == "SSS") || has("SERVER") || has("SRV") {
            OsFamily::WindowsServer
        } else {
            OsFamily::Windows
        }
    } else if has("UBUNTU") {
        if has("SERVER") { OsFamily::UbuntuServer } else { OsFamily::UbuntuDesktop }
    } else if has("KALI") {
        OsFamily::Kali
    } else if has("DEBIAN") {
        OsFamily::Debian
    } else if upper.starts_with("ARCH_") || has("ARCHLINUX") {
        OsFamily::Arch
    } else if [
        "FEDORA", "MINT", "SUSE", "ROCKY", "ALMA", "CENTOS", "RHEL", "MANJARO",
        "POP_OS", "NIXOS", "ELEMENTARY", "ZORIN", "GENTOO", "ALPINE", "LINUX", "ENDEAVOUR", "CACHYOS",
    ]
    .iter()
    .any(|m| has(m))
    {
        OsFamily::Linux
    } else {
        OsFamily::Unknown
    };
    let language = windows
        .then(|| upper.split('_').find_map(language_tag))
        .flatten();
    IsoInfo {
        label: label.to_owned(),
        family,
        language,
        arm: has("A64FRE") || has("ARM64") || has("AARCH64"),
        // "FREE" marks an evaluation image and "FREV" one for volume
        // licences; "CEN…" is Windows Enterprise, which is only ever those.
        keyless: family == OsFamily::Windows && (has("FREE_") || has("FREV_") || upper.starts_with("CEN")),
    }
}

/// Looks at an image file. `None` if it cannot be read as an ISO image.
pub fn inspect(path: &std::path::Path) -> Option<IsoInfo> {
    let file = std::fs::File::open(path).ok()?;
    volume_label(file).map(|label| identify(&label))
}

// ---------------------------------------------------------------------------
// What an installer will accept

/// Why `name` cannot be a Windows user name. `None` if it can.
pub fn windows_user_problem(name: &str) -> Option<&'static str> {
    const RESERVED: [&str; 8] = [
        "administrator", "guest", "defaultaccount", "system", "wdagutilityaccount",
        "network service", "local service", "none",
    ];
    if name.trim().is_empty() {
        Some(t!("Enter a user name."))
    } else if name.len() > 20 {
        Some(t!("A Windows user name can have at most 20 characters."))
    } else if name.chars().any(|c| "\"/\\[]:;|=,+*?<>@".contains(c) || c.is_control()) {
        Some(t!("A Windows user name cannot contain \" / \\ [ ] : ; | = , + * ? < > @"))
    } else if name != name.trim() || name.ends_with('.') {
        Some(t!("A user name cannot start or end with a space, or end with a dot."))
    } else if RESERVED.contains(&name.to_ascii_lowercase().as_str()) {
        Some(t!("Windows keeps this name for itself. Choose another one."))
    } else {
        None
    }
}

/// Why `name` cannot be a Linux user name. `None` if it can.
pub fn linux_user_problem(name: &str) -> Option<&'static str> {
    const RESERVED: [&str; 22] = [
        "root", "daemon", "bin", "sys", "sync", "games", "man", "lp", "mail", "news", "uucp", "proxy",
        "www-data", "backup", "list", "irc", "nobody", "sudo", "adm", "admin", "staff", "users",
    ];
    let mut chars = name.chars();
    let first_ok = chars.next().is_some_and(|c| c.is_ascii_lowercase() || c == '_');
    if name.is_empty() {
        Some(t!("Enter a user name."))
    } else if !first_ok || !chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-') {
        Some(t!("Use lower case letters, digits, - and _ only, starting with a letter."))
    } else if name.len() > 32 {
        Some(t!("A Linux user name can have at most 32 characters."))
    } else if RESERVED.contains(&name) || name.starts_with("systemd-") {
        Some(t!("The system keeps this name for itself. Choose another one."))
    } else {
        None
    }
}

/// A network name for the new computer, made from the VM's name: letters,
/// digits and dashes, at most 15 characters (the limit of Windows).
pub fn computer_name(vm_name: &str) -> String {
    let mut out = String::new();
    for c in vm_name.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c);
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
        if out.len() == 15 {
            break;
        }
    }
    let out = out.trim_end_matches('-');
    if out.is_empty() || out.chars().all(|c| c.is_ascii_digit()) {
        format!("VM-{out}").trim_end_matches('-').to_owned()
    } else {
        out.to_owned()
    }
}

// ---------------------------------------------------------------------------
// Answer files

fn xml(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

/// The form Windows Setup wants a password in: not encryption, only a way
/// to keep it from being read at a glance.
fn windows_password(password: &str) -> String {
    let bytes: Vec<u8> = format!("{password}Password")
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect();
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

/// Keys that only choose which edition is installed. They are the ones
/// Windows Setup itself uses for "I don't have a product key"; they do not
/// activate Windows.
///
/// An evaluation image holds one edition and must not be given a key.
fn edition_key(os: UnattendOs) -> Option<&'static str> {
    match os {
        UnattendOs::WindowsHome => Some("YTMG3-N6DKC-DKB77-7M9GH-8HVX7"),
        UnattendOs::WindowsEvaluation => None,
        _ => Some("VK7JG-NPHTM-C97JM-9MPGT-3V66T"),
    }
}

fn or_default<'a>(value: &'a str, default: &'a str) -> &'a str {
    if value.trim().is_empty() { default } else { value }
}

/// The answer file for an unattended installation of Windows 10 or 11 on a
/// generation 2 virtual machine.
pub fn windows_answer_file(u: &Unattend) -> String {
    const COMPONENT: &str = r#"processorArchitecture="amd64" publicKeyToken="31bf3856ad364e35" language="neutral" versionScope="nonSxS""#;
    let media = xml(or_default(&u.media_language, "en-US"));
    let locale = xml(or_default(&u.locale, "en-US"));
    let user = xml(&u.user);
    let computer = xml(&u.computer_name);
    let password = windows_password(&u.password);
    let key = match edition_key(u.os) {
        Some(key) => format!(
            "\n        <ProductKey>\n          <Key>{key}</Key>\n          <WillShowUI>OnError</WillShowUI>\n        </ProductKey>"
        ),
        None => String::new(),
    };
    let time_zone = if u.time_zone.trim().is_empty() {
        String::new()
    } else {
        format!("\n      <TimeZone>{}</TimeZone>", xml(&u.time_zone))
    };
    format!(
        r#"<?xml version="1.0" encoding="utf-8"?>
<unattend xmlns="urn:schemas-microsoft-com:unattend" xmlns:wcm="http://schemas.microsoft.com/WMIConfig/2002/State">
  <settings pass="windowsPE">
    <component name="Microsoft-Windows-International-Core-WinPE" {COMPONENT}>
      <SetupUILanguage>
        <UILanguage>{media}</UILanguage>
      </SetupUILanguage>
      <InputLocale>{locale}</InputLocale>
      <SystemLocale>{locale}</SystemLocale>
      <UILanguage>{media}</UILanguage>
      <UserLocale>{locale}</UserLocale>
    </component>
    <component name="Microsoft-Windows-Setup" {COMPONENT}>
      <DiskConfiguration>
        <Disk wcm:action="add">
          <DiskID>0</DiskID>
          <WillWipeDisk>true</WillWipeDisk>
          <CreatePartitions>
            <CreatePartition wcm:action="add">
              <Order>1</Order>
              <Type>EFI</Type>
              <Size>300</Size>
            </CreatePartition>
            <CreatePartition wcm:action="add">
              <Order>2</Order>
              <Type>MSR</Type>
              <Size>16</Size>
            </CreatePartition>
            <CreatePartition wcm:action="add">
              <Order>3</Order>
              <Type>Primary</Type>
              <Extend>true</Extend>
            </CreatePartition>
          </CreatePartitions>
          <ModifyPartitions>
            <ModifyPartition wcm:action="add">
              <Order>1</Order>
              <PartitionID>1</PartitionID>
              <Format>FAT32</Format>
              <Label>System</Label>
            </ModifyPartition>
            <ModifyPartition wcm:action="add">
              <Order>2</Order>
              <PartitionID>3</PartitionID>
              <Format>NTFS</Format>
              <Label>Windows</Label>
              <Letter>C</Letter>
            </ModifyPartition>
          </ModifyPartitions>
        </Disk>
      </DiskConfiguration>
      <ImageInstall>
        <OSImage>
          <InstallTo>
            <DiskID>0</DiskID>
            <PartitionID>3</PartitionID>
          </InstallTo>
        </OSImage>
      </ImageInstall>
      <UserData>{key}
        <AcceptEula>true</AcceptEula>
      </UserData>
    </component>
  </settings>
  <settings pass="specialize">
    <component name="Microsoft-Windows-Shell-Setup" {COMPONENT}>
      <ComputerName>{computer}</ComputerName>{time_zone}
    </component>
  </settings>
  <settings pass="oobeSystem">
    <component name="Microsoft-Windows-International-Core" {COMPONENT}>
      <InputLocale>{locale}</InputLocale>
      <SystemLocale>{locale}</SystemLocale>
      <UILanguage>{media}</UILanguage>
      <UserLocale>{locale}</UserLocale>
    </component>
    <component name="Microsoft-Windows-Shell-Setup" {COMPONENT}>
      <OOBE>
        <HideEULAPage>true</HideEULAPage>
        <HideOEMRegistrationScreen>true</HideOEMRegistrationScreen>
        <HideOnlineAccountScreens>true</HideOnlineAccountScreens>
        <HideWirelessSetupInOOBE>true</HideWirelessSetupInOOBE>
        <ProtectYourPC>3</ProtectYourPC>
      </OOBE>
      <UserAccounts>
        <LocalAccounts>
          <LocalAccount wcm:action="add">
            <Name>{user}</Name>
            <DisplayName>{user}</DisplayName>
            <Group>Administrators</Group>
            <Password>
              <Value>{password}</Value>
              <PlainText>false</PlainText>
            </Password>
          </LocalAccount>
        </LocalAccounts>
      </UserAccounts>
    </component>
  </settings>
</unattend>
"#
    )
}

/// Keyboard layouts of Linux that are named like the country they are for.
const KEYBOARDS: [&str; 28] = [
    "us", "gb", "fr", "de", "es", "it", "pt", "br", "be", "ch", "ca", "nl", "se", "no", "dk", "fi", "pl",
    "cz", "sk", "hu", "ro", "tr", "ru", "ua", "gr", "jp", "kr", "ie",
];

/// "fr-FR" → ("fr_FR.UTF-8", Some("fr")).
fn linux_locale(locale: &str) -> (String, Option<&'static str>) {
    let simple = |part: &str, len: std::ops::RangeInclusive<usize>| {
        len.contains(&part.len()) && part.chars().all(|c| c.is_ascii_alphabetic())
    };
    match locale.split_once('-') {
        Some((lang, region)) if simple(lang, 2..=3) && simple(region, 2..=2) => {
            let region_lower = region.to_ascii_lowercase();
            let keyboard = KEYBOARDS.iter().copied().find(|k| *k == region_lower);
            (
                format!("{}_{}.UTF-8", lang.to_ascii_lowercase(), region.to_ascii_uppercase()),
                keyboard,
            )
        }
        _ => ("en_US.UTF-8".to_owned(), None),
    }
}

/// Hashes a password the way `/etc/shadow` stores it (SHA-512 crypt).
pub fn linux_password_hash(password: &str, salt: &[u8]) -> Result<String, String> {
    use sha_crypt::PasswordHasher;
    sha_crypt::ShaCrypt::SHA512
        .hash_password_with_salt(password.as_bytes(), salt)
        .map(|hash| hash.to_string())
        .map_err(|e| format!("Could not prepare the password: {e}"))
}

/// The `user-data` of Ubuntu's automatic installer. The password is stored
/// as a salted hash, never as text.
pub fn ubuntu_user_data(u: &Unattend, salt: &[u8]) -> Result<String, String> {
    if let Some(problem) = linux_user_problem(&u.user) {
        return Err(problem.to_owned());
    }
    let hash = linux_password_hash(&u.password, salt)?;
    let host = computer_name(&u.computer_name).to_ascii_lowercase();
    let (locale, keyboard) = linux_locale(&u.locale);
    let keyboard = keyboard
        .map(|layout| format!("  keyboard:\n    layout: {layout}\n"))
        .unwrap_or_default();
    Ok(format!(
        "#cloud-config\n\
         autoinstall:\n\
         \x20 version: 1\n\
         \x20 identity:\n\
         \x20   hostname: \"{host}\"\n\
         \x20   username: \"{user}\"\n\
         \x20   realname: \"{user}\"\n\
         \x20   password: \"{hash}\"\n\
         \x20 locale: {locale}\n\
         {keyboard}\
         \x20 shutdown: reboot\n",
        user = u.user,
    ))
}

/// Whether `path` is a setup disc made by this application.
pub fn is_setup_disc(path: &str) -> bool {
    let name = crate::util::file_name(path).to_ascii_lowercase();
    name.starts_with("superv-setup") && name.ends_with(".iso")
}

/// Builds the setup disc for an unattended installation.
pub fn setup_disc(u: &Unattend, time: i64) -> Result<Vec<u8>, String> {
    if u.password.is_empty() {
        return Err("Enter a password for the new account.".to_owned());
    }
    match u.os {
        UnattendOs::WindowsPro | UnattendOs::WindowsHome | UnattendOs::WindowsEvaluation => {
            if let Some(problem) = windows_user_problem(&u.user) {
                return Err(problem.to_owned());
            }
            let answers = windows_answer_file(u);
            build_iso("UNATTEND", &[("autounattend.xml", answers.as_bytes())], time)
        }
        UnattendOs::Ubuntu => {
            let mut random = [0u8; 20];
            getrandom::fill(&mut random).map_err(|e| format!("No random numbers available: {e}"))?;
            let user_data = ubuntu_user_data(u, &random[..12])?;
            let id: String = random[12..].iter().map(|b| format!("{b:02x}")).collect();
            let host = computer_name(&u.computer_name).to_ascii_lowercase();
            let meta_data = format!("instance-id: superv-{id}\nlocal-hostname: {host}\n");
            build_iso(
                "cidata",
                &[("user-data", user_data.as_bytes()), ("meta-data", meta_data.as_bytes())],
                time,
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn unattend(os: UnattendOs) -> Unattend {
        Unattend {
            os,
            user: "sam".into(),
            password: "correct horse".into(),
            computer_name: "Lab PC #1".into(),
            media_language: "en-GB".into(),
            locale: "fr-FR".into(),
            time_zone: "Romance Standard Time".into(),
        }
    }

    #[test]
    fn an_image_has_the_expected_structure() {
        let image = build_iso("cidata", &[("user-data", b"hello"), ("meta-data", b"")], 1_796_860_800).unwrap();
        assert_eq!(image.len() % SECTOR, 0);
        // Primary descriptor, Joliet descriptor, terminator.
        let at = |sector: usize| &image[sector * SECTOR..(sector + 1) * SECTOR];
        assert_eq!(&at(16)[..7], b"\x01CD001\x01");
        assert_eq!(&at(17)[..7], b"\x02CD001\x01");
        assert_eq!(&at(17)[88..91], b"%/E");
        assert_eq!(&at(18)[..7], b"\xffCD001\x01");
        // The size is recorded in both byte orders.
        let sectors = (image.len() / SECTOR) as u32;
        assert_eq!(at(16)[80..84], sectors.to_le_bytes());
        assert_eq!(at(16)[84..88], sectors.to_be_bytes());
        assert_eq!(volume_label(Cursor::new(&image)).as_deref(), Some("CIDATA"));
        // The Joliet label keeps its case, which is what Linux shows.
        assert_eq!(&at(17)[40..52], ucs2("cidata").as_slice());
        // The file's bytes are where its directory entry says.
        let root = at(24);
        let name = ucs2("user-data;1");
        let pos = root.windows(name.len()).position(|w| w == name).unwrap();
        let record = &root[pos - 33..];
        let extent = u32::from_le_bytes(record[2..6].try_into().unwrap()) as usize;
        let size = u32::from_le_bytes(record[10..14].try_into().unwrap()) as usize;
        assert_eq!(&image[extent * SECTOR..extent * SECTOR + size], b"hello");
        // 8.3 names for the plain directory.
        assert!(at(23).windows(11).any(|w| w == b"USER_DAT.;1"));
        assert!(at(23).windows(11).any(|w| w == b"META_DAT.;1"));
    }

    #[test]
    fn odd_file_names_are_refused_and_short_names_stay_unique() {
        assert!(build_iso("X", &[("../evil", b"")], 0).is_err());
        assert!(build_iso("X", &[("a b", b"")], 0).is_err());
        assert!(build_iso("X", &[("", b"")], 0).is_err());
        let taken = vec!["AUTOUNAT.XML;1".to_owned()];
        assert_eq!(short_name("autounattend.xml", &[]), "AUTOUNAT.XML;1");
        assert_eq!(short_name("autounattend2.xml", &taken), "AUTOUNA1.XML;1");
        assert_eq!(short_name("user-data", &[]), "USER_DAT.;1");
    }

    #[test]
    fn something_else_is_not_mistaken_for_an_image() {
        assert_eq!(volume_label(Cursor::new(vec![0u8; 40 * SECTOR])), None);
        assert_eq!(volume_label(Cursor::new(b"short".to_vec())), None);
    }

    #[test]
    fn images_are_recognised_by_their_label() {
        let windows = identify("CCCOMA_X64FRE_EN-US_DV9");
        assert_eq!(windows.family, OsFamily::Windows);
        assert_eq!(windows.language.as_deref(), Some("en-US"));
        assert!(!windows.arm);
        assert_eq!(identify("CCCOMA_X64FRE_FR-FR_DV9").language.as_deref(), Some("fr-FR"));
        assert_eq!(identify("SSS_X64FRE_EN-US_DV9").family, OsFamily::WindowsServer);
        assert!(identify("CCCOMA_A64FRE_EN-US_DV9").arm);
        assert_eq!(identify("Ubuntu 26.04.1 LTS amd64").family, OsFamily::UbuntuDesktop);
        assert_eq!(identify("Ubuntu-Server 26.04.1 LTS amd64").family, OsFamily::UbuntuServer);
        assert_eq!(identify("Kubuntu 26.04 LTS amd64").family, OsFamily::UbuntuDesktop);
        assert_eq!(identify("Debian 13.8.0 amd64 n").family, OsFamily::Debian);
        assert_eq!(identify("Kali Linux amd64 n").family, OsFamily::Kali);
        assert_eq!(identify("Fedora-WS-Live-43").family, OsFamily::Linux);
        assert_eq!(identify("Linux Mint 22.3 Cinnamon 64-bit").family, OsFamily::Linux);
        assert_eq!(identify("ARCH_202612").family, OsFamily::Arch);
        assert_eq!(identify("MARCH_BACKUP").family, OsFamily::Unknown);
        // Evaluation and volume-licence images hold one edition, no key.
        let evaluation = identify("CENA_X64FREE_FR-FR_DV9");
        assert_eq!(evaluation.family, OsFamily::Windows);
        assert_eq!(evaluation.language.as_deref(), Some("fr-FR"));
        assert!(evaluation.keyless);
        assert!(identify("CENA_X64FREV_EN-US_DV9").keyless);
        assert!(!windows.keyless);
        let server = identify("SSS_X64FREE_EN-US_DV9");
        assert_eq!(server.family, OsFamily::WindowsServer);
        assert_eq!(server.language.as_deref(), Some("en-US"));
        assert!(!server.keyless && !identify("Ubuntu 26.04 LTS amd64").keyless);
        // The labels of Microsoft's evaluation images, read from the real
        // ones on 2026-12-10 (Windows 11 and 10, Server 2025 to 2012 R2).
        for (label, family) in [
            ("CENA_X64FREE_EN-US_DV9", OsFamily::Windows),
            ("SSS_X64FREE_FR-FR_DV9", OsFamily::WindowsServer),
            ("IR3_SSS_X64FREE_FR-FR_DV9", OsFamily::WindowsServer),
        ] {
            let info = identify(label);
            assert_eq!(info.family, family, "{label}");
            assert!(info.language.is_some() && !info.arm, "{label}");
        }
        assert_eq!(language_tag("fr-fr").as_deref(), Some("fr-FR"));
        assert_eq!(identify("MY_BACKUP").family, OsFamily::Unknown);
        assert_eq!(identify("Ubuntu 26.04 LTS amd64").language, None);
        assert_eq!(OsFamily::Windows.unattended(), Some(UnattendKind::Windows));
        assert_eq!(OsFamily::UbuntuServer.unattended(), Some(UnattendKind::Ubuntu));
        assert_eq!(OsFamily::Debian.unattended(), None);
        assert_eq!(OsFamily::WindowsServer.unattended(), None);
    }

    #[test]
    fn user_names_are_checked_the_way_the_installers_do() {
        assert_eq!(windows_user_problem("Sam"), None);
        assert_eq!(windows_user_problem("Sam Smith"), None);
        assert!(windows_user_problem("").is_some());
        assert!(windows_user_problem("Administrator").is_some());
        assert!(windows_user_problem("a/b").is_some());
        assert!(windows_user_problem("name.").is_some());
        assert!(windows_user_problem(&"x".repeat(21)).is_some());
        assert_eq!(linux_user_problem("sam"), None);
        assert_eq!(linux_user_problem("sam-2_x"), None);
        assert!(linux_user_problem("Sam").is_some());
        assert!(linux_user_problem("2sam").is_some());
        assert!(linux_user_problem("root").is_some());
        assert!(linux_user_problem("sam smith").is_some());
        assert!(linux_user_problem("").is_some());
    }

    #[test]
    fn computer_names_fit_what_windows_allows() {
        assert_eq!(computer_name("Windows 11"), "Windows-11");
        assert_eq!(computer_name("Lab PC #1"), "Lab-PC-1");
        assert_eq!(computer_name("A very long machine name indeed"), "A-very-long-mac");
        assert_eq!(computer_name("2026"), "VM-2026");
        assert_eq!(computer_name("***"), "VM");
        assert!(computer_name("Ünïcode Bøx").len() <= 15);
    }

    #[test]
    fn the_windows_answer_file_is_well_formed_and_escaped() {
        let mut u = unattend(UnattendOs::WindowsPro);
        u.user = "R&D <team>".into();
        u.password = "p<ss\"word&".into();
        let answers = windows_answer_file(&u);
        assert!(answers.contains("<Name>R&amp;D &lt;team&gt;</Name>"));
        // The password is only present in its encoded form.
        assert!(!answers.contains("p<ss"));
        assert!(answers.contains(&windows_password("p<ss\"word&")));
        assert!(answers.contains("<UILanguage>en-GB</UILanguage>"));
        assert!(answers.contains("<UserLocale>fr-FR</UserLocale>"));
        assert!(answers.contains("<TimeZone>Romance Standard Time</TimeZone>"));
        assert!(answers.contains("VK7JG-NPHTM-C97JM-9MPGT-3V66T"));
        assert!(windows_answer_file(&unattend(UnattendOs::WindowsHome)).contains("YTMG3-N6DKC-DKB77-7M9GH-8HVX7"));
        assert!(answers.contains("</ProductKey>\n        <AcceptEula>true</AcceptEula>"));
        // An evaluation image is given no key at all.
        let evaluation = windows_answer_file(&unattend(UnattendOs::WindowsEvaluation));
        assert!(!evaluation.contains("ProductKey") && !evaluation.contains("<Key>"));
        assert!(evaluation.contains("<UserData>\n        <AcceptEula>true</AcceptEula>"));
        // Apart from the key, the two answer files are the same.
        let mut same = u.clone();
        same.os = UnattendOs::WindowsEvaluation;
        let key = "\n        <ProductKey>\n          <Key>VK7JG-NPHTM-C97JM-9MPGT-3V66T</Key>\n          <WillShowUI>OnError</WillShowUI>\n        </ProductKey>";
        assert_eq!(answers.replace(key, ""), windows_answer_file(&same));
        // Every element that is opened is closed again, in order.
        let mut open = Vec::new();
        for tag in answers.split('<').skip(2) {
            let tag = tag.split('>').next().unwrap();
            if let Some(name) = tag.strip_prefix('/') {
                assert_eq!(open.pop().as_deref(), Some(name), "unbalanced at </{name}>");
            } else if !tag.ends_with('/') {
                open.push(tag.split(' ').next().unwrap().to_owned());
            }
        }
        assert!(open.is_empty(), "{open:?}");
        // "Password" in UTF-16, appended to an empty password.
        assert_eq!(windows_password(""), "UABhAHMAcwB3AG8AcgBkAA==");
    }

    #[test]
    fn ubuntu_gets_a_hash_and_never_the_password() {
        let u = unattend(UnattendOs::Ubuntu);
        let data = ubuntu_user_data(&u, b"0123456789ab").unwrap();
        assert!(data.starts_with("#cloud-config\nautoinstall:\n  version: 1\n"));
        assert!(data.contains("    username: \"sam\"\n"));
        assert!(data.contains("    hostname: \"lab-pc-1\"\n"));
        assert!(data.contains("  locale: fr_FR.UTF-8\n"));
        assert!(data.contains("  keyboard:\n    layout: fr\n"));
        assert!(data.contains("    password: \"$6$"));
        assert!(!data.contains("correct horse"));
        // The same salt gives the same hash; another salt another one.
        let again = linux_password_hash("correct horse", b"0123456789ab").unwrap();
        assert!(data.contains(&again));
        assert_ne!(again, linux_password_hash("correct horse", b"ba9876543210").unwrap());
        // An unknown region keeps the installer's default keyboard.
        let mut other = unattend(UnattendOs::Ubuntu);
        other.locale = "en-ZZ".into();
        assert!(!ubuntu_user_data(&other, b"0123456789ab").unwrap().contains("keyboard"));
        other.user = "Root User".into();
        assert!(ubuntu_user_data(&other, b"0123456789ab").is_err());
    }

    /// Writes both kinds of setup disc into the folder named by
    /// `SUPERV_DUMP_DIR`, to look at them with other tools:
    /// `SUPERV_DUMP_DIR=/tmp/x cargo test -- --ignored dump_setup_discs`.
    #[test]
    #[ignore = "writes files for manual inspection"]
    fn dump_setup_discs() {
        let dir = std::path::PathBuf::from(std::env::var("SUPERV_DUMP_DIR").expect("SUPERV_DUMP_DIR"));
        let now = crate::util::now_unix();
        std::fs::write(dir.join("windows.iso"), setup_disc(&unattend(UnattendOs::WindowsPro), now).unwrap()).unwrap();
        std::fs::write(dir.join("ubuntu.iso"), setup_disc(&unattend(UnattendOs::Ubuntu), now).unwrap()).unwrap();
    }

    #[test]
    fn setup_discs_carry_the_right_label_and_file() {
        let windows = setup_disc(&unattend(UnattendOs::WindowsPro), 1_796_860_800).unwrap();
        assert_eq!(volume_label(Cursor::new(&windows)).as_deref(), Some("UNATTEND"));
        let name = ucs2("autounattend.xml;1");
        assert!(windows.windows(name.len()).any(|w| w == name));
        let ubuntu = setup_disc(&unattend(UnattendOs::Ubuntu), 1_796_860_800).unwrap();
        assert_eq!(volume_label(Cursor::new(&ubuntu)).as_deref(), Some("CIDATA"));
        assert!(ubuntu.windows(20).any(|w| w == b"instance-id: superv-"));
        assert!(ubuntu.windows(13).any(|w| w == b"#cloud-config"));

        let mut blank = unattend(UnattendOs::WindowsPro);
        blank.password.clear();
        assert!(setup_disc(&blank, 0).is_err());
        let mut reserved = unattend(UnattendOs::WindowsPro);
        reserved.user = "Guest".into();
        assert!(setup_disc(&reserved, 0).is_err());
    }
}
