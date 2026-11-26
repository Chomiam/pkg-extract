//! Sources de données à accès aléatoire, partageables entre threads.

use std::{fs::File, io, path::Path, sync::Arc};

use aes::Aes128;
use aes::cipher::KeyInit;
use xts_mode::{Xts128, get_tweak_default};

/// Lecture positionnelle (`pread`) : `&self`, donc utilisable depuis plusieurs threads.
pub trait ReadAt: Send + Sync {
    /// Remplit entièrement `buf` à partir de `offset`.
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<()>;
}

pub type Source = Arc<dyn ReadAt>;

fn eof(msg: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::UnexpectedEof, msg)
}

/// Un fichier sur disque.
pub struct FileSource {
    file: File,
    len: u64,
}

impl FileSource {
    pub fn open(path: &Path) -> io::Result<Self> {
        let file = File::open(path)?;
        let len = file.metadata()?.len();
        Ok(Self { file, len })
    }
    pub fn len(&self) -> u64 {
        self.len
    }
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
}

impl ReadAt for FileSource {
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<()> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::FileExt;
            self.file.read_exact_at(buf, offset)
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::FileExt;
            let mut done = 0;
            while done < buf.len() {
                let n = self.file.seek_read(&mut buf[done..], offset + done as u64)?;
                if n == 0 {
                    return Err(eof("fin de fichier inattendue"));
                }
                done += n;
            }
            Ok(())
        }
    }
}

/// Vue décalée sur une autre source.
pub struct SubSource {
    inner: Source,
    base: u64,
}

impl SubSource {
    pub fn new(inner: Source, base: u64) -> Self {
        Self { inner, base }
    }
}

impl ReadAt for SubSource {
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<()> {
        self.inner.read_at(self.base + offset, buf)
    }
}

/// Fichier constitué d'une liste de blocs non contigus.
pub struct BlockListSource {
    inner: Source,
    block_size: u64,
    blocks: Vec<u64>,
}

impl BlockListSource {
    pub fn new(inner: Source, block_size: u64, blocks: Vec<u64>) -> Self {
        Self { inner, block_size, blocks }
    }
}

impl ReadAt for BlockListSource {
    fn read_at(&self, mut offset: u64, mut buf: &mut [u8]) -> io::Result<()> {
        while !buf.is_empty() {
            let idx = (offset / self.block_size) as usize;
            let within = offset % self.block_size;
            let n = ((self.block_size - within) as usize).min(buf.len());
            let blk = *self.blocks.get(idx).ok_or_else(|| eof("lecture hors des blocs du fichier"))?;
            let (head, tail) = std::mem::take(&mut buf).split_at_mut(n);
            self.inner.read_at(blk * self.block_size + within, head)?;
            buf = tail;
            offset += n as u64;
        }
        Ok(())
    }
}

/// Image chiffrée en AES-128-XTS par secteurs de 0x1000 octets (tweak = n° de secteur).
/// Les secteurs avant `start_sector` (le superbloc) sont en clair.
pub struct XtsSource {
    inner: Source,
    xts: Xts128<Aes128>,
    start_sector: u64,
}

pub const XTS_SECTOR: u64 = 0x1000;

impl XtsSource {
    pub fn new(inner: Source, tweak_key: &[u8; 16], data_key: &[u8; 16], start_sector: u64) -> Self {
        let data = <Aes128 as KeyInit>::new_from_slice(data_key).expect("clé AES 128 bits");
        let tweak = <Aes128 as KeyInit>::new_from_slice(tweak_key).expect("clé AES 128 bits");
        Self { inner, xts: Xts128::new(data, tweak), start_sector }
    }
}

impl ReadAt for XtsSource {
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<()> {
        if buf.is_empty() {
            return Ok(());
        }
        let first = offset / XTS_SECTOR;
        let end = offset + buf.len() as u64;
        let last = end.div_ceil(XTS_SECTOR);
        let mut tmp = vec![0u8; ((last - first) * XTS_SECTOR) as usize];
        self.inner.read_at(first * XTS_SECTOR, &mut tmp)?;
        for (i, sector) in tmp.chunks_exact_mut(XTS_SECTOR as usize).enumerate() {
            let idx = first + i as u64;
            if idx >= self.start_sector {
                self.xts.decrypt_sector(sector, get_tweak_default(idx as u128));
            }
        }
        let skip = (offset - first * XTS_SECTOR) as usize;
        buf.copy_from_slice(&tmp[skip..skip + buf.len()]);
        Ok(())
    }
}
