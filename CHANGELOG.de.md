# Änderungen

The German texts for the update hint in the launcher (`tools/signing.py`), from 0.5.2 on. The changelog itself is
`CHANGELOG.md`.

## 0.6.4 – 2026-12-19

Alle Mitspieler brauchen dieselbe Zip.

**Wer von 0.6.3 oder älter kommt:** Sims4Friends starten, warten, bis das Fenster die neue Version anbietet, und auf
„Aktualisieren und neu starten“ klicken, bevor du jemandem beitrittst. Mit der alten Version einem Host beizutreten,
der schon 0.6.4 hat, geht nicht mehr, und die alte Version kann sich die neue auch nicht von diesem Host holen.

### Neu
- Ein Launcher mit einer anderen Version als der des Hosts lädt nach einer Rückfrage die Version des Hosts von
  GitHub, signiert. Das braucht Internet; ohne Internet die Zip von Hand weitergeben.
- „Ereignis planen“, der Stammbaum, die Info-Tafel eines Festivals oder Stipendiums und die Familienrezepte öffnen
  sich nur bei dem Mitspieler, der gefragt hat.

### Behoben
- „Sim ändern“ eines Mitspielers an einem Spiegel schickte den Host in „Sim erstellen“ und beendete die Runde. Der
  Mitspieler bekommt jetzt einen Hinweis.
- Ein Sim, der während der Runde auftauchte (ein Dieb, ein Besucher), war für Mitspieler nach einer Reise unsichtbar.
- Nach einer Reise zeigten die Bedürfnisse eines Mitspielers etwa eine Minute lang falsche Werte.
- Verkaufte ein Mitspieler ein Möbel, auf dem etwas stand, das der Host gekauft hatte, ging das Ding verloren. Es
  landet jetzt im Haushaltsinventar.
- Ein Eintrag in der Warteschlange eines Sims, der bei einem Mitspieler stehen blieb, lässt sich wegklicken, und ein
  Sim, der beim Beitritt bei der Arbeit war, behält dort nicht mehr „bei der Arbeit“.
- Bei eingeschaltetem Autospeichern ging die Aufforderung zu speichern auch an die Mitspieler. Sie bleibt beim Host.

### Bekannt
- Diese Korrekturen liefen mit simulierten Mitspielern und einzeln; eine Runde echter Spieler hat sie noch nicht
  ausprobiert.
- Öffnet der Host „Sim erstellen“, endet die Runde weiterhin für alle. Mitspieler sehen den Menüpunkt weiterhin.
- Solange der Host baut, ist das Spiel weiterhin für alle pausiert.
- Ein frisch gekauftes Pack bleibt in der ersten Runde aus, auch wenn alle es haben.

## 0.6.3 – 2026-12-18

Alle Mitspieler brauchen dieselbe Zip. Im Spiel selbst ändert sich nichts; diese Version hilft bei der Fehlersuche.

### Neu
- Die Version steht im Fenster unter dem Logo.
- Einstellungen: „Testkanal für Entwickler“, standardmäßig aus. Ist er an, kann ein Testwerkzeug auf demselben PC
  lesen, was das Spiel zeigt, und Host und Mitspieler vergleichen, und die Runde wird im Mod-Ordner aufgezeichnet
  (`sims4friends_record-*.bin`, etwa 25 MB pro Stunde; die Dateien können gelöscht werden). Nur einschalten, wenn
  ein Fehler gesucht wird.

### Bekannt
- Am 18.12. von zwei echten Spielern mit 0.6.3 gespielt; die Fehler aus dieser Runde sind in 0.6.4 behoben.
- Solange der Host baut, ist das Spiel weiterhin für alle pausiert.
- Ein frisch gekauftes Pack bleibt in der ersten Runde aus, auch wenn alle es haben.

## 0.6.2 – 2026-12-17

Alle Mitspieler brauchen dieselbe Zip.

### Neu
- Mitspieler können im Kaufmodus Möbel umfärben.
- Wer mit einem beschäftigten Sim reden will, wartet auf ihn, und ein Befehl bricht nicht mehr ab, was ein anderer noch
  sagen wollte.
- Was vor dem Spielen behoben werden muss, steht oben im Fenster, mit einem Knopf für alles.
- Die Lobby sagt nur noch, dass die Packs abgeglichen sind. Welche aus sind und wem sie fehlen, steht im Protokoll, sobald
  die Lobby gesperrt ist.

### Behoben
- Haben zwei Spieler dasselbe Möbelstück in der Hand, wird es nicht mehr unsichtbar: Es fällt dem einen aus der Hand und
  steht dort, wo der andere es hingestellt hat.
- Die Frage, ob ein Sim etwas mag, geht an den Spieler dieses Sims.
- Die Reisekarte des Hosts hält das Spiel nicht mehr für alle an.
- Der Haushalt lädt zuverlässiger von selbst: Kommt das Hauptmenü zurück, klickt Sims4Friends noch einmal.

### Bekannt
- Am 18.12. von zwei echten Spielern mit 0.6.3 gespielt; die Fehler aus dieser Runde sind in 0.6.4 behoben.
- Während der Host baut, ist das Spiel weiterhin für alle pausiert.
- Ein neu gekauftes Pack bleibt in der ersten Runde aus, auch wenn alle es haben.

## 0.6.1 – 2026-12-17

Alle Mitspieler brauchen dieselbe Zip.

### Behoben
- Fotos: Auch die anderen sehen jetzt das Bild. Vorher war ein Foto, das jemand anderes gemacht hat, schwarz. Der
  Spielstand des Hosts behält die Bilder.

### Bekannt
- Bisher nur mit nachgestellten Mitspielern getestet.
- Fotos, die ein Mitspieler mit einer früheren Version gemacht hat, bleiben bei den anderen schwarz.
- Tattoos, die ein Mitspieler zeichnet, werden nicht an die anderen geschickt.

## 0.6.0 – 2026-12-17

Alle Mitspieler brauchen dieselbe Zip.

### Neu
- Das Fenster sieht neu aus: Hosten und Beitreten in einer Leiste links, die Einstellungen als eigene Seite.
- Die Lobby zeigt, wenn das Spiel bei jemandem Script-Mods nicht laden konnte. Welche es sind, sieht der Betroffene selbst.
- Nach einer Reise bleibt das Spiel pausiert, bis der Ladebildschirm bei allen weg ist.
- Wer mitten in der Runde ins Hauptmenü geht oder die Verbindung verliert, hat sie verlassen, genau wie mit geschlossenem
  Spiel: Niemand wartet auf ihn, die Lobby zeigt „Hat die Runde verlassen“, und alle laden gemeinsam mit dem neuesten
  Spielstand neu. Wer die Verbindung noch beim Laden verliert, auf den wird gewartet, und er kann zurückkommen.

### Behoben
- Nach einer Reise sehen Mitspieler Inventar, Beziehungen, Merkmale, Stimmungen und Bestreben wie beim Host. Vorher
  stammten sie von vor der Runde.
- Wer während einer Reise das Spiel schließt, hält die anderen am Ziel nicht mehr auf.
- Kaufmodus als Mitspieler: Ein Objekt, das der Host abgelehnt hat, bleibt nicht mehr auf dem Bildschirm stehen.
- Was sich durch den Kauf eines Mitspielers für alle ändert, kommt jetzt immer bei den anderen an.
- Alte Kopien vom Spielstand des Hosts, die niemand verändert hat, werden entfernt.

### Bekannt
- Am 18.12. von zwei echten Spielern mit 0.6.3 gespielt; die Fehler aus dieser Runde sind in 0.6.4 behoben.
- Zum Neuladen beendet jeder sein Spiel von Hand.
- Löscht ein Mitspieler einen ganzen Raum, werden die Objekte darin für alle verkauft, Wände und Boden bleiben aber stehen.
  Bauen wird noch nicht geteilt.

## 0.5.2 – 2026-12-16

Alle Mitspieler brauchen dieselbe Zip.

### Neu
- Sims4Friends sucht beim Start auf GitHub nach einer neuen Version und zeigt sie oben im Fenster an. Geladen und
  installiert wird sie erst, wenn du auf „Aktualisieren und neu starten“ klickst; angenommen werden nur Versionen mit der
  Signatur des Projekts. In den Einstellungen lässt sich die Suche abschalten. Version 0.5.1 kann das noch nicht, darum
  muss diese Version noch einmal von Hand geladen werden.
