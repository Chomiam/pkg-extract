//! Petits utilitaires de lecture d'entiers et de formatage.

#[inline]
fn arr<const N: usize>(b: &[u8], o: usize) -> [u8; N] {
    b[o..o + N].try_into().expect("slice de taille fixe")
}

pub fn u16le(b: &[u8], o: usize) -> u16 {
    u16::from_le_bytes(arr(b, o))
}
pub fn u32le(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes(arr(b, o))
}
pub fn i32le(b: &[u8], o: usize) -> i32 {
    i32::from_le_bytes(arr(b, o))
}
pub fn u64le(b: &[u8], o: usize) -> u64 {
    u64::from_le_bytes(arr(b, o))
}
pub fn i64le(b: &[u8], o: usize) -> i64 {
    i64::from_le_bytes(arr(b, o))
}
pub fn u32be(b: &[u8], o: usize) -> u32 {
    u32::from_be_bytes(arr(b, o))
}
pub fn u64be(b: &[u8], o: usize) -> u64 {
    u64::from_be_bytes(arr(b, o))
}

/// Chaîne terminée par un octet nul.
pub fn cstr(b: &[u8]) -> String {
    let end = b.iter().position(|&c| c == 0).unwrap_or(b.len());
    String::from_utf8_lossy(&b[..end]).into_owned()
}

/// Taille lisible (« 1,5 Go »).
pub fn human_size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["o", "Ko", "Mo", "Go", "To"];
    let mut v = bytes as f64;
    let mut u = 0;
    while v >= 1024.0 && u < UNITS.len() - 1 {
        v /= 1024.0;
        u += 1;
    }
    if u == 0 {
        format!("{bytes} o")
    } else {
        format!("{v:.1} {}", UNITS[u]).replace('.', ",")
    }
}

/// Nettoie un nom pour l'utiliser comme dossier (Title ID, label DLC…).
pub fn safe_component(s: &str) -> String {
    let out: String = s
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
        .collect();
    if out.is_empty() { "_".into() } else { out }
}

/// Vérifie qu'un chemin relatif venant du PKG ne sort pas du dossier cible.
pub fn is_safe_relative(path: &str) -> bool {
    !path.is_empty()
        && !path.starts_with('/')
        && !path.contains('\\')
        && !path.contains('\0')
        && path.split('/').all(|c| !c.is_empty() && c != "." && c != "..")
}
