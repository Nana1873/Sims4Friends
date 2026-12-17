"""German translations of the texts players see (lang.tr, lang.received).

Key: the English text exactly as in the code; value: the German text with the
same placeholders in the same order. tests/test_lang.py checks both ways.
"""
GERMAN = {
    # notifications
    "Connection to the Sims4Friends launcher lost. Multiplayer is on hold.":
        "Verbindung zum Sims4Friends-Launcher verloren. Mehrspieler ist angehalten.",
    "Nobody is waited for any more. The Sims4Friends pause is lifted.":
        "Es wird auf niemanden mehr gewartet. Die Pause von Sims4Friends ist aufgehoben.",
    "Game paused: waiting for %s. (To play on without them: sims4friends.go in the cheat console)":
        "Spiel pausiert: Warte auf %s. (Ohne sie weiterspielen: sims4friends.go in der Cheat-Konsole)",
    "%s could not travel along.": "%s konnte nicht mitreisen.",
    "%s left the world.": "%s hat die Welt verlassen.",
    "%s missed data and is out of sync. Best: save and load anew together.":
        "%s hat Daten verpasst und ist nicht mehr synchron. Empfehlung: speichern und gemeinsam neu laden.",
    "%s cannot play: %s": "%s kann nicht mitspielen: %s",
    "%s reconnected and missed data. The world of %s differs. Best: save and load anew together.":
        "%s hat sich neu verbunden und dabei Daten verpasst. Die Welt von %s weicht ab. "
        "Empfehlung: speichern und gemeinsam neu laden.",
    "%s joined after the game had started. The world of %s differs. Best: save and load anew together.":
        "%s ist beigetreten, nachdem das Spiel schon lief. Die Welt von %s weicht ab. "
        "Empfehlung: speichern und gemeinsam neu laden.",
    "%s is ready and controls %s.": "%s ist bereit und steuert %s.",
    "%s is ready.": "%s ist bereit.",
    "You now control: %s.": "Du steuerst jetzt: %s.",
    "You now control: %s. (Somebody else controls this Sim too right now.)":
        "Du steuerst jetzt: %s. (Den steuert gerade noch jemand anderes.)",
    "Connected to the host. Waiting to be let in ...": "Mit dem Host verbunden. Warte auf Freigabe ...",
    "The host's travel could not start in your game. Please travel to the same lot yourself.":
        "Die Reise des Hosts konnte in deinem Spiel nicht starten. Bitte selbst zum selben Grundstück reisen.",
    "That only works at the host in multiplayer (%s).": "Das geht im Mehrspieler nur beim Host (%s).",
    "That does not work: %s": "Das geht nicht: %s",
    "%s Please load the same save as the host.": "%s Bitte denselben Spielstand wie der Host laden.",
    "The host is back in the game. %s Please load the same save as the host.":
        "Der Host ist wieder im Spiel. %s Bitte denselben Spielstand wie der Host laden.",
    "The host has no Sim free for you. You are watching.": "Der Host hat keinen Sim für dich frei. Du schaust zu.",
    "Careful: the host played before you were ready. Your world may differ. "
    "Best: the host saves, everybody loads the save again.":
        "Achtung: Der Host hat schon gespielt, bevor du bereit warst. Deine Welt kann abweichen. "
        "Empfehlung: Host speichert, alle laden den Spielstand neu.",
    "The host does not let you play: %s": "Der Host lässt dich nicht mitspielen: %s",
    "The host ended the session.": "Der Host hat die Sitzung beendet.",
    "The host left their world (travel, main menu or end of the game). "
    "Your game goes on locally until the host has loaded a save again.":
        "Der Host hat seine Welt verlassen (Reise, Hauptmenü oder Spielende). "
        "Dein Spiel läuft lokal weiter, bis der Host wieder einen Spielstand geladen hat.",
    "Data from the host got lost. Your game is out of sync. Best: the host saves, everybody loads anew.":
        "Daten vom Host sind verloren gegangen. Dein Spiel ist nicht mehr synchron. "
        "Empfehlung: Host speichert, alle laden neu.",

    # from the host to a player (lang.wire)
    "All other Sims are already controlled.": "Alle anderen Sims werden schon gesteuert.",
    "The host is still waiting for players. What you do only counts once everybody is ready.":
        "Der Host wartet noch auf Mitspieler. Eingaben wirken erst, wenn alle bereit sind.",
    "The save loaded is not the same (host: %s, player: %s).":
        "Es ist nicht derselbe Spielstand geladen (Host: %s, Mitspieler: %s).",
    "The lot loaded is not the same.": "Es ist nicht dasselbe Grundstück geladen.",
    "Not enough money (%d §, there is %d §)": "Geld reicht nicht (%d §, da sind %d §)",
    "%s exists already": "%s gibt es schon",
    "%s cannot go into the household inventory": "%s kann nicht ins Haushaltsinventar",
    "%s does not exist at the host": "%s gibt es beim Host nicht",
    "%s was not created": "%s nicht angelegt",
    "%s is missing": "%s fehlt",
    "Money %+d refused": "Geld %+d abgelehnt",
    "not ready": "nicht bereit",
    "unreadable": "nicht lesbar",
    "rule": "Regel",
    "Sim changed": "Sim gewechselt",
    "unknown": "unbekannt",
    "no Sim": "kein Sim",
    "host is waiting": "Host wartet",
    "somebody else's window": "fremdes Fenster",
    "failed": "fehlgeschlagen",

    # why a recording ended (lang.wire)
    "role change": "Rollenwechsel",
    "left the world": "Welt verlassen",
    "size of %d MB reached": "Größe von %d MB erreicht",
    "unknown error": "unbekannter Fehler",

    # cheat console
    "Usage: sims4friends.say <text>": "Aufruf: sims4friends.say <Text>",
    "Usage: sims4friends.trace on|off": "Aufruf: sims4friends.trace on|off",
    "Usage: sims4friends.record on|off": "Aufruf: sims4friends.record on|off",
    "No multiplayer session active.": "Keine Mehrspieler-Sitzung aktiv.",
    "No multiplayer session active. Launcher: %s.": "Keine Mehrspieler-Sitzung aktiv. Launcher: %s.",
    "The message could not be sent.": "Nachricht konnte nicht gesendet werden.",
    "No players connected.": "Keine Mitspieler verbunden.",
    "Ping sent to %d players ...": "Ping an %d Spieler gesendet ...",
    "Pong from %s: %d ms": "Pong von %s: %d ms",
    "Only the host can stop waiting.": "Nur der Host kann das Warten beenden.",
    "No longer waiting for: %s": "Es wird nicht mehr gewartet auf: %s",
    "nobody": "niemanden",
    "Test window for %s": "Testfenster für %s",
    "Test window opened for: %s": "Testfenster geöffnet für: %s",
    "Trace %s: %d functions": "Spur %s: %d Funktionen",
    "Usage: sims4friends.gamelog on|off": "Aufruf: sims4friends.gamelog on|off",
    "Game warnings in the log: %s": "Warnungen des Spiels im Log: %s",
    "on": "an",
    "off": "aus",
    "The inventory of %s is in the log.": "Inventar von %s steht im Protokoll.",
    "That only works at the host in a loaded world.": "Das geht nur beim Host in einer geladenen Welt.",
    "There is no such player, or they are not ready: %s":
        "Diesen Spieler gibt es nicht oder er ist nicht bereit: %s",
    "Recording only works at the host (start the launcher with \"sims4friends host\").":
        "Aufzeichnen geht nur beim Host (Launcher mit \"sims4friends host\" starten).",
    "Please load a save first, then start the recording.":
        "Bitte zuerst einen Spielstand laden, dann die Aufzeichnung starten.",
    "The recording is already running: %s": "Die Aufzeichnung läuft schon: %s",
    "The recording could not be started: %s": "Die Aufzeichnung konnte nicht gestartet werden: %s",
    "Recording is running: %s (it goes on after travelling; stop it with sims4friends.record off)":
        "Aufzeichnung läuft: %s (läuft nach Reisen weiter; beenden mit sims4friends.record off)",
    "No recording is running.": "Es läuft keine Aufzeichnung.",
    "Recording ended (%s): %d packets, %d KB in %s": "Aufzeichnung beendet (%s): %d Pakete, %d KB in %s",
    "Recording ended: %d packets, %d KB in %s": "Aufzeichnung beendet: %d Pakete, %d KB in %s",

    # sims4friends.status
    "Sims4Friends mod %s": "Sims4Friends-Mod %s",
    "Launcher: %s": "Launcher: %s",
    "connected": "verbunden",
    "not connected": "nicht verbunden",
    "Role: %s": "Rolle: %s",
    "no session": "keine Sitzung",
    "host": "Host",
    "player": "Mitspieler",
    "World ready: %s": "Welt bereit: %s",
    "yes": "ja",
    "no": "nein",
    "yes, for %s": "ja, auf %s",
    "Players: %s": "Spieler: %s",
    "%s (%d) [me]": "%s (%d) [ich]",
    "Recording: running, %d packets, %d KB -> %s": "Aufzeichnung: läuft, %d Pakete, %d KB -> %s",
    "Routine commands (only counted): %d": "Routine-Befehle (nur gezählt): %d",
    "Hook errors: %s": "Hook-Fehler: %s",
    "Log: %s": "Protokoll: %s",
    "(memory only)": "(nur im Speicher)",
    "  %s (%d): %s, Sim: %s, packets sent: %d": "  %s (%d): %s, Sim: %s, gesendete Pakete: %d",
    "ready": "bereit",
    "loading/not ready": "lädt/nicht bereit",
    "Host: waiting (pause) = %s, commands run/dropped = %d/%d, gaps = %d":
        "Host: wartet (Pause) = %s, Befehle ausgeführt/verworfen = %d/%d, Lücken = %d",
    "Host: world changed since loading = %s": "Host: Welt seit dem Laden verändert = %s",
    "Player: %s, let in by the host: %s, Sim: %s": "Mitspieler: %s, Freigabe vom Host: %s, Sim: %s",
    "local game halted": "lokales Spiel angehalten",
    "local (not in multiplayer yet)": "lokal (noch nicht im Mehrspieler)",
    "  played in = %d, failed = %d, backlog = %d, gaps = %d, commands sent = %d":
        "  eingespielt = %d, fehlgeschlagen = %d, Rückstau = %d, Lücken = %d, Befehle gesendet = %d",
}
