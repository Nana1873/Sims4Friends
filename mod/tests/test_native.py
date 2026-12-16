"""Direct loading from the main menu (native.py) without the game."""
import os
import sys
import struct
import threading
import time
import unittest

sys.path.insert(0, os.path.dirname(os.path.dirname(os.path.abspath(__file__))))

from sims4friends_mod import native, proto  # noqa: E402

FUNCTION = native._HEAD + b"\x9b\x60\xff\xff" + native._TAIL
TEXTS = b"x\0" + native.CAN_GO + b"\0y\0" + native.GO + b"\0"


class FindTest(unittest.TestCase):
    def test_finds_the_function_once_or_not_at_all(self):
        self.assertEqual(len(FUNCTION), 109)
        self.assertEqual(native.find_call(b"\xcc" * 33 + FUNCTION + b"\xcc" * 9, TEXTS), 33)
        for code, texts in ((b"\xcc" * 500, TEXTS), (FUNCTION * 2, TEXTS), (FUNCTION, b"x\0" + native.GO + b"\0"),
                            (FUNCTION[:60] + b"\x00" + FUNCTION[61:], TEXTS)):
            with self.assertRaises(native.NativeError):
                native.find_call(code, texts)

    def test_header(self):
        head = bytearray(1024)
        head[:2] = b"MZ"
        struct.pack_into("<I", head, 0x3C, 0x80)
        head[0x80:0x84] = b"PE\0\0"
        struct.pack_into("<H", head, 0x86, 2)
        struct.pack_into("<H", head, 0x94, 240)
        for i, (name, size, at) in enumerate(((b".text", 0x500, 0x1000), (b".rdata", 0x70, 0x2000))):
            struct.pack_into("<8sII", head, 0x80 + 24 + 240 + 40 * i, name, size, at)
        self.assertEqual(native.sections(bytes(head)), {b".text": (0x1000, 0x500), b".rdata": (0x2000, 0x70)})
        with self.assertRaises(native.NativeError):
            native.sections(b"\0" * 1024)

    @unittest.skipUnless(os.name == "nt", "Windows only")
    def test_leaves_another_program_alone(self):
        # Reads this very process for real; python.exe has no such menu.
        with self.assertRaises(native.NativeError) as caught:
            native.Program()
        self.assertIn("is not there", str(caught.exception))


    @unittest.skipUnless(os.name == "nt", "Windows only")
    def test_another_thread_makes_the_call(self):
        # For real: a thread that fetches messages, like the one of a window.
        import ctypes
        seen, ready, user = [], threading.Event(), ctypes.windll.user32

        def pump():
            message = ctypes.create_string_buffer(64)
            user.PeekMessageW(message, None, 0, 0, 0)
            ready.set()
            while user.GetMessageW(message, None, 0, 0) > 0:
                pass
        thread = threading.Thread(target=pump, daemon=True)
        thread.start()
        ready.wait()

        @ctypes.CFUNCTYPE(ctypes.c_bool, ctypes.c_char_p, ctypes.c_void_p, ctypes.c_void_p, ctypes.c_void_p)
        def function(name, args, result, context):
            seen.append((name, ctypes.string_at(args, 24), context, threading.get_ident() == thread.ident))
            if name == b"unknown":
                return False
            ctypes.memmove(result, struct.pack("<IIB", native.TYPE_BOOL, 0, name == native.GO), 9)
            return True

        class Here(native.Program):
            def _find(self, start):
                return ctypes.cast(function, ctypes.c_void_p).value
        program = Here()
        self.assertEqual(program.threads()[0], threading.get_ident())
        names = (native.CAN_GO, native.GO, b"unknown")
        for name, want in zip(names, (False, True, None)):
            program.ask(name, thread.ident)
            for _ in range(200):
                done, answer = program.answer()
                if done:
                    break
                time.sleep(0.01)
            self.assertEqual((done, answer), (True, want))
        self.assertEqual(program.last, (0, 0, 0))
        self.assertEqual(seen, [(n, b"\0" * 24, None, True) for n in names])
        for _ in range(50):
            program.nudge()             # nothing open: called no more
        program.close()
        user.PostThreadMessageW(thread.ident, 0x12, 0, 0)
        thread.join(5)
        self.assertEqual((thread.is_alive(), len(seen)), (False, 3))


class FakeProgram(object):
    last = None

    def __init__(self, answers, window=8, delay=0):
        self.answers, self.window, self.delay, self.asked, self.closed = list(answers), window, delay, [], 0

    def threads(self):
        return 7, self.window

    def ask(self, name, thread):
        assert thread == 8
        self.asked.append(name)
        self.left = self.delay

    def nudge(self):
        self.left -= 1

    def answer(self):
        if self.left > 0:
            return False, None
        return True, (self.answers.pop(0) if self.asked[-1] == native.CAN_GO else True)

    def close(self):
        self.closed += 1


class LoaderTest(unittest.TestCase):
    def run_it(self, program, seconds=60):
        loader = native.Loader(lambda: program)
        for tenth in range(seconds * 10):
            done = loader.step(tenth / 10.0)
            if done is not None:
                self.assertEqual(program.closed, 1)
                return done, int(tenth / 10.0)
        return None, None

    def test_waits_for_the_menu_then_loads_once(self):
        program = FakeProgram([None, None, False, True], delay=3)
        self.assertEqual(self.run_it(program), (True, 2))
        self.assertEqual(program.asked, [native.CAN_GO] * 4 + [native.GO])

    def test_gives_up_when_the_menu_keeps_saying_no(self):
        program = FakeProgram([None] + [False] * 100)
        self.assertEqual(self.run_it(program), (False, 8))
        self.assertNotIn(native.GO, program.asked)

    def test_gives_up_when_the_window_never_answers(self):
        program = FakeProgram([True], delay=10 ** 6)
        self.assertEqual(self.run_it(program, 200), (False, 120))

    def test_waits_until_there_is_a_window(self):
        program = FakeProgram([True], window=None)
        self.assertEqual(self.run_it(program), (None, None))
        self.assertEqual(program.asked, [])

    def test_unknown_program(self):
        def broken():
            raise native.NativeError("found 0 times")
        self.assertIs(native.Loader(broken).step(0.0), False)


class WireTest(unittest.TestCase):
    def test_fields_are_left_out_unless_used(self):
        self.assertNotIn("resume", proto.Session().to_obj())
        self.assertTrue(proto.parse_session(proto.json_bytes(proto.Session(resume=True).to_obj())).resume)
        self.assertNotIn(b"loading", proto.mod_state_frame(False))
        self.assertTrue(proto.mod_state_frame(False, loading=False).endswith(b',"packs":null,"loading":false}'))


if __name__ == "__main__":
    unittest.main()
