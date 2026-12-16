import ast
import json
import os
import shutil
import sys
import tempfile
import unittest

# Works as "python -I -m unittest" (from mod/, package "tests") and as
# "python -I -m unittest discover -s tests" (top-level modules): mod/ and
# tests/ are put on sys.path here and nothing is imported relatively. No
# bytecode either: a sims4friends_mod/__pycache__ would end up in the .ts4script.
sys.dont_write_bytecode = True
_HERE = os.path.dirname(os.path.abspath(__file__))
for _path in (_HERE, os.path.dirname(_HERE)):
    if _path not in sys.path:
        sys.path.insert(0, _path)

from sims4friends_mod import lang, link, proto           # noqa: E402
from sims4friends_mod.lang_de import GERMAN               # noqa: E402

PKG_DIR = os.path.join(os.path.dirname(_HERE), "sims4friends_mod")
# Calls whose first argument is an English text for the player (or for another player's mod).
FIRST_ARGUMENT = {"tr", "wire", "Text", "notify"}
SECOND_ARGUMENT = {"console"}       # Runtime.console(connection, text, ...)


def _literal(node):
    if isinstance(node, getattr(ast, "Str", ())) and not isinstance(node, getattr(ast, "Constant", ())):
        return node.s                                     # Python 3.7
    if isinstance(node, getattr(ast, "Constant", ())) and isinstance(node.value, str):
        return node.value
    return None


def texts_in_the_mod():
    """{English text: where} of every literal the mod passes to the calls above."""
    found = {}
    for name in sorted(os.listdir(PKG_DIR)):
        if not name.endswith(".py") or name.startswith("lang"):
            continue
        with open(os.path.join(PKG_DIR, name), encoding="utf-8") as handle:
            tree = ast.parse(handle.read())
        for node in ast.walk(tree):
            if not isinstance(node, ast.Call):
                continue
            func = node.func
            called = func.id if isinstance(func, ast.Name) else func.attr if isinstance(func, ast.Attribute) else ""
            at = 0 if called in FIRST_ARGUMENT else 1 if called in SECOND_ARGUMENT else None
            if at is None or len(node.args) <= at:
                continue
            text = _literal(node.args[at])
            if text is not None:
                found.setdefault(text, "%s:%d" % (name, node.lineno))
    return found


class LangTest(unittest.TestCase):
    def tearDown(self):
        lang.set_language("en")

    def test_switching(self):
        self.assertEqual(lang.language(), "en")
        self.assertEqual(lang.tr("%s left the world."), "%s left the world.")
        lang.set_language("de")
        self.assertEqual(lang.language(), "de")
        self.assertEqual(lang.tr("%s left the world.") % "Ben", "Ben hat die Welt verlassen.")
        for code in ("de-DE", "DE", " de_AT.UTF-8 "):
            lang.set_language(code)
            self.assertEqual(lang.language(), "de", code)
        for code in ("en", "fr", "", None, 7, object()):
            lang.set_language(code)
            self.assertEqual(lang.language(), "en", code)

    def test_missing_entries_stay_english(self):
        lang.set_language("de")
        self.assertEqual(lang.tr("Nothing like this is in the table: %s"), "Nothing like this is in the table: %s")
        self.assertEqual(lang.received("Nothing like this either"), "Nothing like this either")
        self.assertEqual(lang.received(""), "")

    def test_received_with_values(self):
        refused = "The host does not let you play: The save loaded is not the same (host: Slot A, player: Slot B)."
        self.assertEqual(lang.received(refused), refused)          # English here: as it came
        lang.set_language("de")
        self.assertEqual(lang.received("failed"), "fehlgeschlagen")
        self.assertEqual(lang.received("Not enough money (160 §, there is 10 §)"), "Geld reicht nicht (160 §, da sind 10 §)")
        self.assertEqual(lang.received("Money +128 refused"), "Geld +128 abgelehnt")
        self.assertEqual(lang.received("Money many refused"), "Money many refused")      # %+d takes a number only
        self.assertEqual(lang.received("501 is missing"), "501 fehlt")
        # a value that is a text itself is translated too
        self.assertEqual(lang.received(refused), "Der Host lässt dich nicht mitspielen: Es ist nicht derselbe "
                                                 "Spielstand geladen (Host: Slot A, Mitspieler: Slot B).")

    def test_texts_for_the_log_and_for_the_player(self):
        text = lang.Text("%s cannot play: %s", "Cem", lang.Received("The lot loaded is not the same."))
        lang.set_language("de")
        self.assertEqual(text.english(), "Cem cannot play: The lot loaded is not the same.")
        self.assertEqual(text.local(), "Cem kann nicht mitspielen: Es ist nicht dasselbe Grundstück geladen.")
        self.assertEqual(lang.Plain("on").local(), "on")
        self.assertEqual(lang.Joined(", ", [lang.Text("yes"), "x"]).local(), "ja, x")
        self.assertEqual(lang.Text("%d %s", "not a number", "x").local(), "%d %s")   # broken: never raises
        self.assertEqual(lang.Text("no value %s").local(), "no value %s")

    def test_every_text_has_a_translation_and_every_translation_a_text(self):
        used = texts_in_the_mod()
        self.assertGreater(len(used), 50)
        for text, where in sorted(used.items()):
            self.assertIn(text, GERMAN, "no German text for %r (%s)" % (text, where))
        for english, german in sorted(GERMAN.items()):
            self.assertIn(english, used, "translation without a text in the mod: %r" % english)
            self.assertEqual(lang.placeholders(english), lang.placeholders(german), english)
            self.assertNotEqual(german.strip(), "", english)


class LanguageFromTheLauncherTest(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.mkdtemp()
        self.addCleanup(shutil.rmtree, self.tmp)
        self.addCleanup(lang.set_language, "en")
        self.link = link.Link(self.tmp, "t")

    def write(self, **fields):
        config = dict({"ipc_port": 27462, "token": "abc"}, **fields)
        with open(os.path.join(self.tmp, link.CONFIG_NAME), "w", encoding="utf-8") as handle:
            json.dump(config, handle)

    def test_the_config_sets_the_language(self):
        self.write(language="de")
        self.assertEqual(self.link._read_config(), (27462, "abc"))
        self.assertEqual(lang.language(), "de")
        self.assertEqual(proto.read_mod_config(os.path.join(self.tmp, link.CONFIG_NAME)), (27462, "abc"))
        self.write(language="")
        self.link._read_config()
        self.assertEqual(lang.language(), "en")
        self.write(language="de")
        self.link._read_config()
        self.write()                    # an older launcher: no field
        self.link._read_config()
        self.assertEqual(lang.language(), "en")
        self.write(language=["de"])
        self.assertEqual(proto.read_mod_settings(os.path.join(self.tmp, link.CONFIG_NAME)), (27462, "abc", ""))


if __name__ == "__main__":
    unittest.main()


import test_roles                                       # noqa: E402  (the module only: its tests run there)
from sims4friends_mod import log, wire                    # noqa: E402


class GermanInTheGameTest(test_roles.HostCase):
    """The player sees German, the log stays English."""

    def setUp(self):
        test_roles.HostCase.setUp(self)
        lang.set_language("de")
        self.addCleanup(lang.set_language, "en")

    def console_text(self):
        return "\n".join(line for line, _ctx in self.fake.console)

    def test_host(self):
        self.become_host(ready=(1,))
        self.assertTrue(self.noted("Ben ist bereit"))
        self.assertTrue(any("Notice: Ben is ready" in line for line in log.recent()))
        self.fake.execute("sims4friends.status")
        text = self.console_text()
        for german in ("Rolle: Host", "Welt bereit: ja", "Spieler: Hanna (0) [ich], Ben (1)", "Ben (1): bereit",
                       "Host: wartet (Pause) = nein"):
            self.assertIn(german, text)
        state = [lang.english(line) for line in self.rt.status_lines()]
        self.assertIn("Role: host", state)
        self.assertIn("Host: world changed since loading = yes", state)
        self.fake.execute("sims4friends.go")
        self.assertIn("Es wird nicht mehr gewartet auf: niemanden", self.console_text())

    def test_player(self):
        bb = sys.modules["build_buy"]
        self.link.session("client", 2, [(0, "Hanna"), (2, "Cem")])
        self.fake.tick()
        self.fake.finish_loading()
        self.link.control(0, "assign", sim_id=102, sim_name="Sim2 Test", shared=False, dirty=False, accepted=True)
        self.fake.tick()
        self.assertTrue(self.noted("Du steuerst jetzt: Sim2 Test."))
        self.fake.execute("sims4friends.status")
        self.assertIn("Mitspieler: lokales Spiel angehalten, Freigabe vom Host: ja", self.console_text())
        self.link.take()
        bb.c_api_buildbuy_session_begin(77, 1)
        bb.c_api_modify_household_funds(-160, 4242, 5, 77)
        self.fake.tick()
        seq = [q for q, name, _a in (wire.decode_command(d) for _p, ch, d in self.link.take() if ch == test_roles.proto.CH_COMMAND)
               if name == wire.BUY_COMMAND][0]
        self.link.control(0, "done", seq=seq, result=wire.REFUSED + "Not enough money (160 §, there is 10 §)", ms=1)
        self.fake.tick()
        self.assertTrue(self.noted("Das geht nicht: Geld reicht nicht (160 §, da sind 10 §)"))
        self.assertTrue(any("Notice: That does not work: Not enough money (160 §, there is 10 §)" in line
                            for line in log.recent()))
        bb.c_api_buildbuy_session_end(77, 1, 0)
        self.link.control(0, "refused", reason="The save loaded is not the same (host: A, player: B).")
        self.fake.tick()
        self.assertTrue(self.noted("Der Host lässt dich nicht mitspielen: Es ist nicht derselbe Spielstand geladen "
                                   "(Host: A, Mitspieler: B)."))
        self.assertTrue(any("Notice: The host does not let you play: The save loaded is not the same" in line
                            for line in log.recent()))
