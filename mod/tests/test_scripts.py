import importlib._bootstrap_external
import os
import shutil
import sys
import tempfile
import types
import unittest
import zipfile

sys.dont_write_bytecode = True
_HERE = os.path.dirname(os.path.abspath(__file__))
for _path in (_HERE, os.path.dirname(_HERE)):
    if _path not in sys.path:
        sys.path.insert(0, _path)

from sims4friends_mod import proto, scripts               # noqa: E402


class ScriptsTest(unittest.TestCase):
    def setUp(self):
        self.dir = tempfile.mkdtemp()
        self.addCleanup(shutil.rmtree, self.dir)
        self.known = dict(sys.modules)
        self.path = list(sys.path)
        self.addCleanup(self.restore)

    def restore(self):
        for name in set(sys.modules) - set(self.known):
            del sys.modules[name]
        sys.modules.update(self.known)
        sys.path[:] = self.path
        for name in [n for n in sys.path_importer_cache if n.startswith(self.dir)]:
            del sys.path_importer_cache[name]

    def add(self, name, entries):
        path = os.path.join(self.dir, name)
        with zipfile.ZipFile(path, "w") as archive:
            for entry in entries:
                archive.writestr(entry, entries[entry] if isinstance(entries, dict) else b"")
        sys.path.append(path)

    def loaded(self, *names):
        for name in names:
            sys.modules[name] = types.ModuleType(name)

    def test_only_archives_with_missing_modules_are_named(self):
        self.add("good.ts4script", ["zz_good/__init__.pyc", "zz_good/a.pyc", "README.txt", "zz_good/source.py"])
        self.add("half.ts4script", ["zz_half/__init__.pyc", "zz_half/a.pyc"])
        self.add("bad.ts4script", ["zz_bad.pyc"])
        self.loaded("zz_good", "zz_good.a", "zz_half")
        check = scripts.Check()
        self.assertEqual(check.failed(), ())                  # the game may still be loading
        self.assertEqual(check.failed(), ("bad.ts4script", "half.ts4script"))
        self.loaded("zz_half.a")                              # later after all
        self.assertEqual(check.failed(), ("bad.ts4script",))

    def test_caches_packed_by_mistake_are_no_failure(self):
        self.add("cache.ts4script", ["zz_mod.pyc", "zz/__pycache__/x.cpython-312.pyc", "zz/__pycache__/__init__.cpython-37.pyc"])
        self.loaded("zz_mod")
        check = scripts.Check()
        check.failed()
        self.assertEqual(check.failed(), ())

    def test_a_damaged_archive_did_not_load(self):
        path = os.path.join(self.dir, "broken.ts4script")
        with open(path, "wb") as f:
            f.write(b"no zip")
        sys.path += [path, path.upper(), self.dir, os.path.join(self.dir, "gone.ts4script")]
        check = scripts.Check()
        check.failed()
        self.assertEqual(check.failed(), ("broken.ts4script",))

    def test_the_other_multiplayer_mod_is_never_opened(self):
        self.add("S4MP.ts4script", ["zz_other.pyc"])
        os.mkdir(os.path.join(self.dir, "S4MP mod"))
        self.add(os.path.join("S4MP mod", "core.ts4script"), ["zz_core.pyc"])
        self.assertEqual(scripts.archives(), [])

    def test_python_forgets_a_module_that_failed_to_import(self):
        def pyc(source):
            return importlib._bootstrap_external._code_to_timestamp_pyc(compile(source, "x", "exec"), 0, 0)
        self.add("bad.ts4script", {"zz_raises.pyc": pyc("raise RuntimeError()")})
        self.add("half.ts4script", {"zz_pkg/__init__.pyc": pyc(""), "zz_pkg/old.pyc": pyc("from os import gone"),
                                    "zz_pkg/good.pyc": pyc("")})
        self.add("good.ts4script", {"zz_fine.pyc": pyc("")})
        for name in ("zz_raises", "zz_pkg", "zz_pkg.old", "zz_pkg.good", "zz_fine"):
            try:
                __import__(name)
            except Exception:
                pass
        check = scripts.Check()
        check.failed()
        self.assertEqual(check.failed(), ("bad.ts4script", "half.ts4script"))
        self.assertEqual(check._left["half.ts4script"], ["zz_pkg.old"])

    def test_the_launcher_hears_names_only_if_there_are_any(self):
        self.assertNotIn(b"failed_mods", proto.mod_state_frame(False))
        self.assertTrue(proto.mod_state_frame(False, failed_mods=("a.ts4script",)).endswith(b',"failed_mods":["a.ts4script"]}'))


if __name__ == "__main__":
    unittest.main()
