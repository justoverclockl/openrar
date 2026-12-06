# OpenRar

Gestore di archivi veloce e moderno, scritto in Rust. Funziona su Windows, macOS e Linux (Ubuntu).

![OpenRar](docs/screenshot.png)

- **Apre ed estrae**: ZIP, 7Z, RAR (fino a RAR 7), TAR, TAR.GZ, GZ
- **Crea**: ZIP, 7Z, TAR, TAR.GZ, con 6 livelli di compressione, dizionario (7Z), archivio solido (7Z)
- **Password**: AES-256 per ZIP e 7Z (in 7Z anche i nomi dei file possono essere cifrati)
- **Veloce**: compressione, estrazione e verifica in parallelo su tutti i core del processore
- Verifica degli archivi, conversione tra formati, aggiunta ed eliminazione di file (ZIP e TAR)
- Interfaccia chiara o scura, trascina e rilascia, ricerca, archivi recenti
- In Windows: "Estrai qui" e "Aggiungi ad archivio" nel menu del tasto destro

## Scaricare

Gli installer sono nella pagina **[Releases](https://github.com/justoverclockl/openrar/releases)**:

| Sistema | File |
|---|---|
| Windows 10/11 (64 bit) | `OpenRar-<versione>-windows-x64-setup.exe` oppure la versione portatile `.zip` |
| macOS 11 o successivo (Apple Silicon e Intel) | `OpenRar-<versione>-macos-universal.dmg` |
| Ubuntu / Debian | `openrar_<versione>_amd64.deb` → `sudo apt install ./openrar_<versione>_amd64.deb` |
| Altre distribuzioni Linux | `OpenRar-<versione>-linux-x64.tar.gz` |

L'app per macOS non è firmata con un certificato Apple: la prima volta aprila con clic destro → **Apri**.

## Pubblicare una nuova versione

1. Cambia `version` in `Cargo.toml` (per esempio `1.0.1`).
2. Crea e invia un tag con lo stesso numero:
   ```
   git commit -am "OpenRar 1.0.1"
   git tag v1.0.1
   git push origin main --tags
   ```
3. GitHub Actions compila Windows, macOS e Ubuntu e pubblica gli installer nella pagina Releases
   (circa 15 minuti).

## Compilare da soli

Serve [Rust](https://rustup.rs) (e su Windows Visual Studio con gli strumenti C++).

```
cargo build --release
```

Su Ubuntu servono prima: `sudo apt install build-essential libgtk-3-dev libxkbcommon-dev`.

Installer:
- Windows: `makensis installer\windows\openrar.nsi` ([NSIS](https://nsis.sourceforge.io)) → `dist\`
- macOS: `bash installer/macos/make-dmg.sh 1.0.0` → `dist/`
- Ubuntu: `cargo install cargo-deb && cargo deb` → `target/debian/`

Opzioni da riga di comando:

```
openrar [archivio o cartella]       apre un archivio o una cartella
openrar --extract-here <archivio>   estrae accanto all'archivio, in una cartella con il suo nome
openrar --add <file...>             apre la finestra "Crea archivio" con questi file
openrar --screenshot <file.png>     salva un'immagine della finestra ed esce
openrar --write-icons <cartella>    rigenera le icone in assets/
```

## Limiti

- I file RAR si possono aprire, verificare ed estrarre, ma non creare: la compressione RAR è
  proprietaria. Usa "Converti" per trasformarli in ZIP o 7Z.
- Aggiungere o eliminare file dentro un archivio esistente è possibile per ZIP e TAR; per 7Z e RAR
  usa "Converti".

## Licenza

MIT. La lettura dei RAR usa la libreria gratuita UnRAR di Alexander Roshal (vedi `LICENSE`).
