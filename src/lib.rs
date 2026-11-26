//! Bibliothèque de lecture / extraction des PKG PS4.
//!
//! Chaîne de lecture d'un PKG :
//!
//! ```text
//! fichier .pkg ─┬─ en-tête + table d'entrées (param.sfo, icon0.png, license.dat…) → sce_sys/
//!               └─ image PFS externe (chiffrée AES-XTS, clé dérivée de l'EKPFS)
//!                    └─ uroot/pfs_image.dat (compressé PFSC / zlib)
//!                         └─ image PFS interne → arborescence du jeu
//! ```
//!
//! Seuls les « fake PKG » (fpkg, produits par les outils de dump / OpenOrbis) sont
//! déchiffrables : ils utilisent des clés publiques connues. Les PKG officiels Sony
//! (retail) nécessitent des clés propres à la console et ne sont pas supportés.

pub mod bytes;
pub mod crypto;
pub mod extract;
pub mod io;
pub mod keys;
pub mod names;
pub mod package;
pub mod pfs;
pub mod scan;
pub mod sfo;
pub mod update;

pub use extract::{Cancelled, ExtractStats, extract_package};
pub use package::{Package, PkgKind};
