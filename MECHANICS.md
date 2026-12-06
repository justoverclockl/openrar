# OpenRar – mechanics sheet

Values read from the original program (WinRAR.exe, x64, Italian UI) with the Ghidra
decompiler. OpenRar's code is written from this sheet, not from the decompiled code.

## Compression profile defaults — `FUN_14015b13c` (profile loader)

| Setting | Default | Source |
|---|---|---|
| Method (compression level) | 3 = "Normale" | `Method`, read at 0x14015cfd0, default 3 |
| Dictionary size | 32 MB (0x2000000) | `DictSize`/`DictSizeKB` default 0x8000 KB, 0x14015d147 |
| Legacy (LZ) dictionary | 4 MB (0x400000) | `DictSizeLZ`, 0x14015d04f |
| Solid archive | off | `Solid`, default 0 |
| Test after compression | off | `Test`, default 0 |
| Overwrite mode | 0 = ask before overwriting | `Overwrite`, default 0 |
| Recovery record size | 1000 (unit unknown; RAR-only, not used by OpenRar) | `RecSize`, default 1000 — **estimated** unit |

## Compression levels — string table at 0x1403694be

0 Memorizzazione (store) · 1 Più veloce · 2 Veloce · 3 Normale · 4 Buono · 5 Migliore.

OpenRar maps them onto its writers:
- ZIP (Deflate): levels 0, 1, 3, 6, 8, 9.
- 7z (LZMA2): presets 0, 1, 3, 5, 7, 9.
- TAR.GZ (gzip): levels 0, 1, 3, 6, 8, 9 (TAR has no compression).

## Dictionary normalisation — `FUN_14015fc90`

1. If size ≤ 4 GB and not a power of two → round **down** to a power of two.
2. Clamp to minimum 1 MB and maximum 64 GB.
3. If above 4 GB → round down to a whole number of GB.

Choices offered in the dialog: 1, 2, 4, 8, 16, 32, 64, 128, 256, 512 MB, 1 GB … (OpenRar offers up to 1 GB; LZMA2 caps at 1.5 GB).

## Saved profile settings — `FUN_14015789c` (profile writer)

ArcName, Update/Fresh/SyncFiles (update mode), Overwrite, Move (delete files after archiving),
Solid, Test, RecEnabled/RecSize, Lock, Method, DictSize, EncryptHeaders, SeparateArc
(each file to separate archive), VolumeSize (split to volumes), mtime/ctime/atime, Paths*.

OpenRar implements: archive name, format, level, dictionary, solid (7z), test after,
delete originals after, password (ZIP AES-256 / 7z AES-256), encrypt names (7z),
split into volumes (estimated, not implemented in first version), separate archives.

## Main window — string table near 0x140369150, column headers 0x14035bfa0

Toolbar: Archivia (Add), Estrai in (Extract to), Verifica (Test), Visiona (View),
Elimina (Delete), Trova (Find), Info, Ripara (Repair), Converti, Autoestraente.
Columns: Nome, Dimensione, Compresso, Tipo, Modificato, CRC32 (+ Rapporto).

## Update / overwrite modes — strings 0x140369348..0x14036943e

Update: Aggiungi e sostituisci · Aggiungi ed aggiorna · Aggiorna solo i file esistenti · Sincronizza.
Overwrite on extract: Chiedi prima di sovrascrivere · Sovrascrivi tutti i file · Salta i file esistenti.

## Format support in OpenRar

RAR creation is a proprietary algorithm (RARLAB licence), so OpenRar **reads/extracts/tests**
RAR (v1.5–v7) via the free UnRAR library and **creates** ZIP, 7Z, TAR and TAR.GZ.
