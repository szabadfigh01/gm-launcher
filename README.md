# gm-launcher

Windows-telepítő segéd Rustban. **A repóba csak a launcher kerül**; a scriptek, telepítők és debloat eszközök helyben maradnak a launcher mellett.

## Tartalom-mappák

```
geomsoft\
  gm-launcher.exe
  PowerShell_Scripts\   *.ps1 — automatikusan megjelenik (a "_" kezdetű nem)
  Software\             offline telepítők
  Apps\                 *.toml — kis alkalmazások (winget / choco azonosító)
  Debloat\
    Presets\            *.toml — lépések sorozata
    Tools\<név>\        debloat eszközök; ha van update.ps1, a felületről frissíthető
```

A változások futás közben is megjelennek.

## Script fejléc (nem kötelező)

```powershell
# gm:name = QGIS telepítő
# gm:category = Nagy telepítők
# gm:description = Rövid leírás
# gm:order = 10
# gm:requires = Software\QGIS-*.msi
# gm:hidden = true
# gm:window = true      # saját konzolablakban fut (ha kérdez valamit)
```

Ékezetes scriptet UTF-8 **BOM-mal** ments, különben a PowerShell 5.1 elrontja a betűket.

## Fordítás

Kell: Rust (rustup) és a Visual Studio Build Tools C++ komponense.

```powershell
cargo test
cargo run              # fejlesztői változat, admin nélkül
cargo build --release  # target\release\gm-launcher.exe, admin jogot kér
```

A launcher a mappáját és a felette lévőket (illetve azok `geomsoft` almappáját) nézi át. Más hely: `--root <mappa>`.

A **Próbaüzem** induláskor be van kapcsolva: ilyenkor semmi nem fut le, a napló mutatja a parancsokat.

## Önfrissítés beállítása (egyszer)

1. `cargo install rsign2 --version 0.7.0 --locked`, majd `rsign generate -E -W -p gm.pub -s gm.key` (a `-E` kötelező: a launcher csak Ed25519 aláírást ellenőriz)
2. GitHub repó → Settings → Secrets and variables → Actions:
   - Secret `GM_SECRET_KEY`: a `gm.key` teljes tartalma
   - Variable `GM_PUBKEY`: a `gm.pub` második sora
3. A `gm.key` ne kerüljön a repóba és a pendrive-ra. Aki megszerzi, rendszergazdaként futó kódot küldhet a gépekre.
4. Kiadás: verzió emelése a `Cargo.toml`-ban, majd `v0.2.0` tag feltöltése.

Az önfrissítés publikus repót feltételez.
