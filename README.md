# DisplaySwitch

Kleine, portable Windows-App zum Umschalten zwischen Bildschirm-Profilen, z. B. „nur Monitor“ und
„nur Fernseher“. Ein Profil legt fest, welche Bildschirme aktiv sind, welcher davon der
Hauptbildschirm ist, dazu Auflösung, Bildwiederholrate und Drehung. Nicht benötigte Bildschirme
werden abgeschaltet.

- Zwei Exe-Dateien mit je ca. 350 KB, ohne Installation und ohne Laufzeitumgebung (Windows 10/11, x64).
- Die Tray-App braucht im Leerlauf nur wenige MB Arbeitsspeicher.
- Alle Einstellungen stehen in `displayswitch.json` **neben der Exe**. Den Ordner kann man auf
  einen USB-Stick oder einen anderen Rechner kopieren.

## Benutzung

1. Die Bildschirme in Windows wie gewünscht einstellen, z. B. mit Win+P → „Nur PC-Bildschirm“
   oder in Einstellungen → Anzeige.
2. `displayswitch.exe` starten. Im Infobereich der Taskleiste erscheint das Symbol.
   Rechtsklick → **„Als Profil speichern…“** und einen Namen eingeben
   (z. B. „Monitor“).
3. Für jede weitere Einstellung wiederholen (z. B. „TV“).

Danach gibt es vier Wege umzuschalten:

| Weg | Bedienung |
|---|---|
| Tray-Menü | Rechtsklick → Profil wählen; das aktive Profil hat ein Häkchen |
| Linksklick auf das Symbol | wechselt zum nächsten Profil |
| Tastenkürzel | Standard `Ctrl+Alt+Shift+1`, `…+2` usw. (in der Reihenfolge der Profile) – geht auch blind, wenn auf dem aktiven Bildschirm nichts zu sehen ist |
| Kommandozeile | siehe unten |

Weitere Menüpunkte:
- **Einstellungen…** öffnet ein Fenster:
  - je Profil Name, Tastenkürzel, Reihenfolge und Hauptbildschirm, auch Löschen geht hier,
  - je Bildschirm eines Profils Auflösung, Bildwiederholrate und Drehung,
  - allgemein die Rückfrage „Behalten?“ und den Autostart.

  Beim Tastenkürzel drückt man die gewünschte Kombination einfach im Eingabefeld. Das Feld kennt
  keine Win-Taste: Kürzel mit `Win` nur in der JSON-Datei eintragen (sie bleiben erhalten, solange
  man sie im Fenster nicht ändert).

  Geschrieben wird erst mit „Speichern“. Geänderte Bildschirm-Einstellungen wirken beim nächsten
  Umschalten auf das Profil. Alle Auflösungen eines Bildschirms nennt Windows nur, solange er aktiv
  ist; bei einem abgeschalteten stehen nur die gespeicherte und die empfohlene zur Wahl. Für die
  volle Auswahl also erst auf ein Profil mit diesem Bildschirm umschalten. Wer gewagte Modi
  ausprobiert, schaltet vorher am besten die Rückfrage ein.
  Solange das Fenster offen ist, reagieren die Tastenkürzel nicht. „JSON-Datei öffnen“ führt zur
  Datei selbst; ist sie fehlerhaft, öffnet sie sich gleich.
  „Mit Windows starten“ legt einen Eintrag unter `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`
  an. Das ist der einzige Registry-Zugriff der App.

Zeigt die Maus auf das Symbol, nennt ein Tooltip das aktive Profil mit Tastenkürzel und
Bildschirmen, dazu die weiteren Profile mit ihren Kürzeln.

## Kommandozeile

```powershell
displayswitch-cli.exe TV            # Profil anwenden (gleichwertig: apply TV)
displayswitch-cli.exe save Monitor  # aktuelle Konfiguration als Profil speichern
displayswitch-cli.exe list          # Profile anzeigen
displayswitch-cli.exe info          # erkannte Bildschirme anzeigen (Fehlersuche)
```

Rückgabewert: `0` erfolgreich, `1` Fehler, `2` falscher Aufruf bzw. unbekanntes Profil.

Bei Profilnamen ist die Groß- und Kleinschreibung egal, gilt aber nur für Buchstaben ohne
Umlaut („tv“ = „TV“, aber „ä“ ≠ „Ä“). Heißt ein Profil wie ein Befehl (`info`, `list`, `save`,
`help`), ist es nur über `apply <Name>` erreichbar.

`displayswitch.exe TV` schaltet still um und eignet sich damit für Verknüpfungen und das Stream Deck.
Fehler erscheinen als Meldung. Diese Exe hat kein Konsolenfenster, deshalb setzt sie in
PowerShell bzw. cmd keinen Rückgabewert. Für Skripte daher `displayswitch-cli.exe` verwenden.

## Konfigurationsdatei

Alles bis auf `Win`-Kürzel lässt sich auch im Fenster „Einstellungen“ einstellen.
Änderungen an der Datei gelten nach dem Speichern sofort.

```json
{
  "confirm_revert_seconds": 0,
  "profiles": [
    { "name": "Monitor", "hotkey": "Ctrl+Alt+Shift+1", "displays": [ … ] },
    { "name": "TV",      "hotkey": "Ctrl+Alt+Shift+2", "displays": [ … ] }
  ]
}
```

- `hotkey`: Kombination aus `Ctrl`/`Strg`, `Alt`, `Shift`, `Win` und einer Taste (`0`–`9`,
  `A`–`Z`, `F1`–`F24`, `Num0`–`Num9`, `Pos1`, `Ende`, `Einfg`, `Entf`, Pfeiltasten …).
  Fehlt das Feld oder ist es leer, hat das Profil kein Tastenkürzel.
  `Ctrl+Alt+Ziffer` besser vermeiden: Das entspricht AltGr und würde auf einer deutschen
  Tastatur `² ³ { [ ] }` abfangen.
- `confirm_revert_seconds`: Bei einem Wert größer 0 fragt die App nach dem Umschalten
  „Behalten?“ und schaltet ohne Antwort nach dieser Zeit zurück. Standard ist `0` (aus).
  `displayswitch-cli.exe` fragt nie, damit Skripte nicht hängen bleiben.
- `displays` wird von „Speichern“ geschrieben und muss nicht von Hand bearbeitet werden. Nach dem
  Ändern von Auflösung oder Bildwiederholrate im Fenster fehlt dort `signal`: Das genaue Timing
  bestimmt dann Windows beim Umschalten.

## Wie es funktioniert

Die App nutzt die Windows-CCD-API (`QueryDisplayConfig` / `SetDisplayConfig`), dieselbe
Schnittstelle wie Win+P.

- **Wiedererkennen der Bildschirme:** Die Kennung der Grafikkarte (LUID) ändert sich bei jedem
  Neustart und wird deshalb nicht gespeichert. Beim Umschalten erkennt die App jeden Bildschirm
  in dieser Reihenfolge wieder:
  1. am Gerätepfad,
  2. an EDID (Hersteller/Produkt) und Anschluss,
  3. nur an der EDID, aber nur wenn das eindeutig ist.

  Danach setzt sie die aktuelle LUID ein.
- **Ausgeschalteter Bildschirm:** Fehlt ein Bildschirm des Profils, ändert die App nichts und
  meldet „… nicht gefunden – ist er angeschlossen und eingeschaltet?“.
- **Unpassende Auflösung:** Passt die gespeicherte Auflösung nicht mehr (z. B. nach einem
  Treiberwechsel), schaltet die App trotzdem um und lässt Windows Auflösung und Position wählen.
- **DPI-Skalierung und HDR** gehören nicht zum Profil. Windows merkt sich beides ohnehin
  für jeden Bildschirm.

## Bauen

Voraussetzungen: Rust (`stable-x86_64-pc-windows-msvc`) und die Visual Studio Build Tools mit
dem Workload „Desktopentwicklung mit C++“.

```powershell
cargo test
cargo build --release   # → target\release\displayswitch.exe und displayswitch-cli.exe
```

Die Exe-Dateien werden mit statischer C-Laufzeit gebaut (`.cargo/config.toml`), brauchen also
kein VC++-Redistributable. Das Symbol erzeugt `tools/make-icon.ps1`.

### CI und Releases

GitHub Actions (`.github/workflows/ci.yml`) führt bei jedem Push auf
`windows-latest` Clippy (Warnungen gelten als Fehler), die Tests und einen Release-Build aus.
Die beiden Exe-Dateien liegen danach als Artefakt am Workflow-Lauf.

Für ein Release die Version in `Cargo.toml` erhöhen, committen und einen passenden Tag pushen:

```powershell
git tag v0.2.0
git push origin v0.2.0
```

Der Workflow legt dann ein GitHub-Release mit `displayswitch.exe` und `displayswitch-cli.exe` an.
Wurde das Release samt Tag schon auf der GitHub-Seite angelegt, hängt er nur die Dateien an und
lässt die Beschreibung stehen.
Passt der Tag nicht zur Version in `Cargo.toml`, bricht er ab.
