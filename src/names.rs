//! Noms de fichiers des entrées de la table PKG (copiées dans sce_sys/).

/// Nom (relatif à `sce_sys/`) d'une entrée connue, ou `None` pour les entrées internes
/// (digests, clés, métas…) qui ne sont pas des fichiers.
pub fn entry_file_name(id: u32) -> Option<String> {
    let s = |x: &str| Some(x.to_string());
    match id {
        0x0400 => s("license.dat"),
        0x0401 => s("license.info"),
        0x0402 => s("nptitle.dat"),
        0x0403 => s("npbind.dat"),
        0x0404 => s("selfinfo.dat"),
        0x0406 => s("imageinfo.dat"),
        0x0407 => s("target-deltainfo.dat"),
        0x0408 => s("origin-deltainfo.dat"),
        0x0409 => s("psreserved.dat"),
        0x1000 => s("param.sfo"),
        0x1001 => s("playgo-chunk.dat"),
        0x1002 => s("playgo-chunk.sha"),
        0x1003 => s("playgo-manifest.xml"),
        0x1004 => s("pronunciation.xml"),
        0x1005 => s("pronunciation.sig"),
        0x1006 => s("pic1.png"),
        0x1007 => s("pubtoolinfo.dat"),
        0x1008 => s("app/playgo-chunk.dat"),
        0x1009 => s("app/playgo-chunk.sha"),
        0x100A => s("app/playgo-manifest.xml"),
        0x100B => s("shareparam.json"),
        0x100C => s("shareoverlayimage.png"),
        0x100D => s("save_data.png"),
        0x100E => s("shareprivacyguardimage.png"),
        0x1200 => s("icon0.png"),
        0x1201..=0x121F => Some(format!("icon0_{:02}.png", id - 0x1201)),
        0x1220 => s("pic0.png"),
        0x1240 => s("snd0.at9"),
        0x1241..=0x125F => Some(format!("pic1_{:02}.png", id - 0x1241)),
        0x1260 => s("changeinfo/changeinfo.xml"),
        0x1261..=0x127F => Some(format!("changeinfo/changeinfo_{:02}.xml", id - 0x1261)),
        0x1280 => s("icon0.dds"),
        0x1281..=0x129F => Some(format!("icon0_{:02}.dds", id - 0x1281)),
        0x12A0 => s("pic0.dds"),
        0x12C0 => s("pic1.dds"),
        0x12C1..=0x12DF => Some(format!("pic1_{:02}.dds", id - 0x12C1)),
        0x1400..=0x147F => Some(format!("trophy/trophy{:02}.trp", id - 0x1400)),
        0x1600..=0x1609 => Some(format!("keymap_rp/{:03}.png", id - 0x1600 + 1)),
        0x1610..=0x17F9 => {
            let n = id - 0x1610;
            Some(format!("keymap_rp/{:02}/{:03}.png", n / 10, n % 10 + 1))
        }
        _ => None,
    }
}

/// Entrées internes de la structure PKG (jamais écrites comme fichiers).
pub fn is_internal_entry(id: u32) -> bool {
    id < 0x0400
}
