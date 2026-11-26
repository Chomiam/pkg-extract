fn main() {
    // Dépôt GitHub (owner/repo) utilisé pour la vérification des mises à jour.
    println!("cargo:rerun-if-env-changed=PKGX_REPO");
    slint_build::compile("ui/app.slint").expect("compilation de l'interface Slint");
}
