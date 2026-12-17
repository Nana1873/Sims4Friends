import ast
import os
import re
import sys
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

MOD_DIR = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
PKG_DIR = os.path.join(MOD_DIR, "sims4friends_mod")

# Library features newer than Python 3.7 that ast.parse cannot catch.
DENY = (
    r"\.removeprefix\(", r"\.removesuffix\(", r"\bcreate_server\(", r"threading\.excepthook",
    r"math\.prod\(", r"\bLiteral\b", r"shlex\.join\(", r"importlib\.metadata", r"\bdataclasses\b",
    r"functools\.cached_property", r"\bzoneinfo\b", r"\basyncio\b", r"\bssl\b", r"\bctypes\b",
    r"time\.time_ns\(", r"\bTypedDict\b", r"\bProtocol\b\(", r"math\.dist\(", r"\bmatch\s+\w+:\s*$",
)
# Only modules the game ships for certain (plus the package's own).
ALLOWED_IMPORTS = {
    "base64", "collections", "contextlib", "json", "os", "queue", "socket", "struct", "sys", "threading", "time",
    "traceback", "types", "gc", "weakref", "select", "re", "zipfile", "_ctypes", "hashlib",
    # game modules, imported lazily inside functions
    "build_buy", "omega", "game_services", "sims4", "zone", "services", "clock", "distributor", "protocolbuffers", "ui",
    "situations", "objects", "server", "server_commands", "routing", "interactions", "graph_algos", "zone_spin_up_service",
}


def sources():
    for name in sorted(os.listdir(PKG_DIR)):
        if name.endswith(".py"):
            with open(os.path.join(PKG_DIR, name), encoding="utf-8") as handle:
                yield name, handle.read()


class SyntaxTest(unittest.TestCase):
    def test_python37_syntax(self):
        names = []
        for name, src in sources():
            if sys.version_info[:2] == (3, 7):
                compile(src, name, "exec")            # the game's own version
            else:
                ast.parse(src, filename=name, feature_version=(3, 7))
            names.append(name)
        for required in ("__init__.py", "proto.py", "link.py", "gamehooks.py", "runtime.py"):
            self.assertIn(required, names)

    def test_no_newer_library_features(self):
        for name, src in sources():
            for pattern in DENY:
                self.assertIsNone(re.search(pattern, src, re.M), "%s uses %s" % (name, pattern))
            tree = ast.parse(src)
            for node in ast.walk(tree):
                newer = tuple(getattr(ast, kind) for kind in ("NamedExpr", "Match") if hasattr(ast, kind))
                if newer:
                    self.assertNotIsInstance(node, newer, name)
                if isinstance(node, ast.JoinedStr):
                    self.fail("%s uses an f-string (kept out to avoid 3.8+ '=' specifiers)" % name)
                if isinstance(node, ast.BinOp) and isinstance(node.op, ast.BitOr):
                    for side in (node.left, node.right):
                        self.assertNotIsInstance(side, (ast.Dict, ast.DictComp), "%s merges dicts with |" % name)
                if isinstance(node, ast.arguments):
                    self.assertEqual(getattr(node, "posonlyargs", []), [], name)

    def test_only_expected_imports(self):
        for name, src in sources():
            for node in ast.walk(ast.parse(src)):
                if isinstance(node, ast.Import):
                    roots = [alias.name.split(".")[0] for alias in node.names]
                elif isinstance(node, ast.ImportFrom) and node.level == 0:
                    roots = [node.module.split(".")[0]]
                else:
                    continue
                for root in roots:
                    self.assertIn(root, ALLOWED_IMPORTS, "%s imports %s" % (name, root))

    def test_package_holds_only_sources_and_the_stub(self):
        for dirpath, dirnames, filenames in os.walk(PKG_DIR):
            self.assertNotIn("__pycache__", dirnames, "stale bytecode would be zipped into the mod")
            for filename in filenames:
                self.assertTrue(filename.endswith(".py") or filename == "_autoload.pyc", filename)

    def test_autoload_stub_is_reproducible_python37_bytecode(self):
        sys.path.insert(0, os.path.join(MOD_DIR, "tools"))
        try:
            import make_autoload_stub
        finally:
            sys.path.pop(0)
        with open(os.path.join(PKG_DIR, "_autoload.pyc"), "rb") as handle:
            data = handle.read()
        self.assertEqual(data, make_autoload_stub.build())
        self.assertEqual(data[:4], b"\x42\x0d\x0d\x0a")      # magic 3394 = Python 3.7
        self.assertEqual(data[4:16], b"\x00" * 12)

    def test_import_without_game_is_inert(self):
        for name in ("omega", "game_services", "sims4", "zone"):
            self.assertNotIn(name, sys.modules)
        import sims4friends_mod
        from sims4friends_mod import log
        self.assertEqual(sims4friends_mod._state, "no-game")
        self.assertIsNone(log.path())
        self.assertFalse(hasattr(sys, "_sims4friends_state") and sys._sims4friends_state.get("runtime"))
        self.assertFalse(os.path.exists(os.path.join(MOD_DIR, "sims4friends_mod.log")))


if __name__ == "__main__":
    unittest.main()
