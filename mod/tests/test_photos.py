"""Pictures of photos (photos.py): search in the program, check, numbers, the way to everybody."""
import base64
import os
import struct
import sys
import unittest

sys.dont_write_bytecode = True
_HERE = os.path.dirname(os.path.abspath(__file__))
for _path in (_HERE, os.path.dirname(_HERE)):
    if _path not in sys.path:
        sys.path.insert(0, _path)

from sims4friends_mod import native, photos, proto, wire   # noqa: E402
import test_roles                                                    # noqa: E402

OWN = 0x8800000000000001        # as the game numbers the first photo
CAMERA = "2,0,0,102"


def jpeg(text=b"picture", width=144, height=108, frame=b"\xff\xc0"):
    return (b"\xff\xd8\xff\xe0\x00\x10JFIF\0\1\1\0\0\1\0\1\0\0" + frame + struct.pack(">HBHHB", 8, 8, height, width, 0) +
            b"\xff\xda\x00\x02" + text + b"\xff\xd9")


def arg(number, style=258):
    return "%d,%d,%d,%d,0,0,,happy" % (number, photos.TYPE, photos.GROUP | style, style)


def message(number, data):
    return {"id": number, "jpeg": base64.b64encode(data).decode("ascii")}


class FakeStore(object):
    """The pictures in the program, as photos.Store."""

    def __init__(self, pictures=()):
        self.pictures = dict(pictures)

    def read(self, number):
        return self.pictures.get(number)

    def write(self, number, data):
        assert number not in self.pictures
        self.pictures[number] = data


def program(uses=1):
    """Code with the shapes of the real one -> (code, offset of the store's place, offset of the writer)."""
    code = bytearray(b"\xcc" * 0x1000)
    getter, filt, writer, place = 0x100, 0x200, 0x800, 0xF00

    def put(at, data):
        code[at:at + len(data)] = data
        return at + len(data)

    def jump(at, target):
        return put(at, struct.pack("<i", target - at - 4))
    jump(put(getter, b"\x48\x8b\x05"), place)
    put(getter + 7, b"\xc3")
    at = put(filt + 0x33, b"\x81\x7a\x08\x5f\xb3\x8d\xe8\x0f\x85\0\0\0\0\x3d\x00\x00\x80\x00\x0f\x84\0\0\0\0"
                          b"\x48\x8b\x49\x20\x48\x85\xc9\x0f\x84")
    for step in (b"\xff\x50\x68", b"\xff\x50\x68", b"\xff\x50\x30", b"\xff\x52\x38", b"\x4c\x8b\x49\x50",
                 b"\x48\x8b\x41\x60", b"\x48\x8b\x4f\x20\xe8"):
        at = put(at + 8, step)
    at = jump(at, writer)
    put(put(at + 8, b"\xff\x50\x40") + 8, b"\xff\x50\x10")
    for i in range(uses):
        at = jump(put(0x600 + 0x40 * i, b"\xe8"), getter + 0x10 * i)
        jump(put(at, b"\x48\x85\xc0\x74\x0f\x48\x8d\x55\xd7\x48\x8b\xc8\xe8"), filt)
    return bytes(code), place, writer


class StoreTest(unittest.TestCase):
    def test_finds_both_places_or_nothing(self):
        code, place, writer = program()
        self.assertEqual(photos.find(code), (place, writer))
        self.assertEqual(photos.find(bytearray(code)), (place, writer))
        for other in (b"\xcc" * 500, code + code, program(uses=0)[0], program(uses=2)[0],
                      code.replace(b"\xff\x52\x38", b"\xff\x52\x40"), code.replace(b"\x48\x8b\x05", b"\x48\x8b\x0d")):
            with self.assertRaises(native.NativeError):
                photos.find(other)

    @unittest.skipUnless(os.name == "nt", "Windows only")
    def test_leaves_another_program_alone(self):
        with self.assertRaises(native.NativeError):     # python.exe has no pictures
            photos.Store()

    @unittest.skipUnless(os.name == "nt", "Windows only")
    def test_reads_and_writes_like_the_program(self):
        import ctypes
        P, pictures, calls = ctypes.c_void_p, {}, []

        def method(result, *args):
            kind = ctypes.CFUNCTYPE(result, *args)
            return lambda function: kind(function)

        def table(methods):
            """An object whose first field points to its functions -> its address."""
            functions = (P * 20)()
            for offset, function in methods.items():
                functions[offset // 8] = ctypes.cast(function, P).value
            thing = (P * 8)(ctypes.addressof(functions))
            keep.extend((functions, thing, methods))
            return ctypes.addressof(thing)
        keep, current = [], []

        @method(P, P, P, P)
        def fetch(stream, out, size):
            ctypes.memmove(out, current[0], size)
            return size
        seek = method(ctypes.c_bool, P, P, ctypes.c_ulong)(lambda stream, at, way: True)
        size = method(P, P)(lambda stream: len(current[0]))
        stream = table({0x38: size, 0x50: seek, 0x60: fetch})
        entry = table({0x30: method(P, P)(lambda e: stream), 0x40: method(P, P)(lambda e: calls.append("close")),
                       0x10: method(P, P)(lambda e: calls.append("release"))})

        @method(ctypes.c_bool, P, P, P, ctypes.c_ulong, ctypes.c_ulong, ctypes.c_ulong, P)
        def open_(database, key, out, access, how, share, more):
            current[:] = [pictures[k] for k in [ctypes.string_at(key, 16)] if k in pictures]
            if current:
                P.from_address(out).value = entry
            return bool(current)

        @method(ctypes.c_bool, P, P, P, P, P, ctypes.c_ulong)
        def write(database, key, data, length, memory, flags):
            pictures[ctypes.string_at(key, 16)] = ctypes.string_at(data, length)
            return True
        database = table({0x68: open_})
        store = (P * 5)(0, 0, 0, 0, None)
        place = P(ctypes.addressof(store))

        class Here(photos.Store):
            def _find(self):
                return ctypes.addressof(place), ctypes.cast(write, P).value
        here = Here()
        with self.assertRaises(native.NativeError):
            here.read(OWN)                              # the program is not that far yet
        store[4] = database
        self.assertIsNone(here.read(OWN))
        for data in (jpeg(), jpeg(b"x" * 90000)):
            here.write(OWN, data)
            self.assertEqual(list(pictures), [struct.pack("<QII", OWN, 0xE88DB35F, 0x800000)])
            self.assertEqual(here.read(OWN), data)
        self.assertEqual(calls, ["close", "release"] * 2)


class PhotosTest(unittest.TestCase):
    def test_only_whole_pictures_of_a_sensible_size(self):
        photos.check(jpeg())
        for bad in (b"", b"\xff\xd8\xff\xd9", jpeg()[:-1], b"GIF89a" + jpeg(), jpeg(width=0), jpeg(height=9999),
                    jpeg(frame=b"\xff\xc9"), jpeg(frame=b"\xff\xe1"), jpeg(b"x" * photos.MAX_BYTES),
                    jpeg()[:20] + b"\xff\xc0\xff\xff" + jpeg()[24:]):
            with self.assertRaises(photos.PhotoError):
                photos.check(bad)

    def test_shares_under_a_number_made_from_the_picture(self):
        store = FakeStore({OWN: jpeg(), OWN + 1: jpeg(b"two"), OWN + 2: b"no picture"})
        mine = photos.Photos(lambda: store)
        args, pictures = mine.share((CAMERA, arg(OWN), arg(OWN + 1), arg(OWN + 2), arg(OWN + 3), "odd"))
        numbers = [number for number, _data in pictures]
        self.assertEqual([data for _number, data in pictures], [jpeg(), jpeg(b"two")])
        self.assertEqual(args, (CAMERA, arg(numbers[0]), arg(numbers[1]), arg(OWN + 2), arg(OWN + 3), "odd"))
        self.assertEqual([n >> 59 for n in numbers], [OWN >> 59] * 2)    # still the same way round
        self.assertEqual(len({OWN, OWN + 1} | set(numbers)), 4)
        self.assertEqual([store.pictures[n] for n in numbers], [jpeg(), jpeg(b"two")])
        self.assertEqual(mine.share((CAMERA, arg(OWN)))[0][1], arg(numbers[0]))

    def test_takes_in_only_what_fits_its_number(self):
        store = FakeStore()
        mine = photos.Photos(lambda: store)
        number = photos.number_for(jpeg(), OWN)
        for wrong, data in ((OWN, jpeg()), (number, jpeg(b"other")), ("1", jpeg()), (None, jpeg()), (-1, jpeg()),
                            (1 << 64, jpeg()), (number, b"x")):
            with self.assertRaises(photos.PhotoError):
                mine.receive(wrong, data)
        self.assertEqual((store.pictures, mine.shared), ({}, {}))
        self.assertTrue(mine.receive(number, jpeg()) and mine.receive(number, jpeg()))
        self.assertEqual(store.pictures, {number: jpeg()})

    def test_does_without_an_unknown_program(self):
        tries = []

        def broken():
            tries.append(1)
            raise native.NativeError("found 0 times")
        mine = photos.Photos(broken)
        args = (CAMERA, arg(OWN))
        self.assertEqual((mine.share(args), mine.share(args)), ((args, []), (args, [])))
        number = photos.number_for(jpeg(), OWN)
        self.assertFalse(mine.receive(number, jpeg()))
        self.assertEqual((tries, list(mine.shared)), ([1], [number]))     # others may still show it

    def test_keeps_the_newest(self):
        mine = photos.Photos(FakeStore)
        mine.KEEP_BYTES = 2 * len(jpeg(b"0")) + 1
        made = [jpeg(b"%d" % i) for i in range(3)]
        for data in made:
            mine.receive(photos.number_for(data, OWN), data)
        self.assertEqual(list(mine.shared.values()), made[1:])


class HostPhotoTest(test_roles.HostCase):
    def setUp(self):
        super().setUp()
        self.store = FakeStore({OWN: jpeg()})
        self.rt.photos = photos.Photos(lambda: self.store)
        self.number = photos.number_for(jpeg(), OWN)

    def got(self):
        return sorted((p, m["id"]) for p, m in self.link.controls(kind="photo"))

    def test_the_hosts_photo_goes_to_everybody_under_the_new_number(self):
        self.become_host(ready=(1, 2))
        self.fake.execute(photos.COMMAND, CAMERA, arg(OWN))
        self.assertEqual(self.fake.executed[-1][:2], (photos.COMMAND, (CAMERA, arg(self.number))))
        self.assertEqual(self.got(), [(1, self.number), (2, self.number)])
        self.make_ready(3)                                  # comes later: it gets what is not in its save
        self.assertEqual(self.got()[-1], (3, self.number))
        self.assertEqual(self.link.controls(3, "photo")[0][1]["jpeg"], message(1, jpeg())["jpeg"])

    def test_the_hosts_photo_from_before_anybody_was_there(self):
        self.link.session("host", 0, self.PEERS[:1])
        self.fake.tick()
        self.fake.finish_loading()
        self.fake.execute(photos.COMMAND, CAMERA, arg(OWN))
        self.link.session("host", 0, self.PEERS)
        self.make_ready(1)
        self.assertEqual(self.got(), [(1, self.number)])

    def test_a_players_photo_is_there_before_it_is_made(self):
        self.become_host()
        self.store.pictures.clear()
        self.link.control(1, "photo", **message(self.number, jpeg()))
        self.link.game(1, proto.CH_COMMAND, wire.encode_command(1, photos.COMMAND, (CAMERA, arg(self.number))))
        self.fake.tick()
        self.assertEqual(self.store.pictures, {self.number: jpeg()})
        self.assertEqual(self.got(), [(2, self.number), (3, self.number)])
        self.assertEqual(self.fake.executed[-1][:2], (photos.COMMAND, (CAMERA, arg(self.number))))

    def test_nothing_from_strangers_and_no_junk(self):
        self.become_host(ready=(1, 2))
        for peer, fields in ((3, message(self.number, jpeg())), (1, message(OWN, jpeg())), (1, {"id": self.number}),
                             (1, {"id": self.number, "jpeg": "?"}), (1, {"id": self.number, "jpeg": 7})):
            self.link.control(peer, "photo", **fields)
        self.fake.tick()
        self.assertEqual((self.got(), self.rt.photos.shared), ([], {}))
        self.assertEqual(self.store.pictures, {OWN: jpeg()})

    def test_the_round_is_over(self):
        self.become_host(ready=(1,))
        self.fake.execute(photos.COMMAND, CAMERA, arg(OWN))
        self.link.inbound.put(("down", "test"))             # only the launcher is gone for a moment
        self.fake.tick()
        self.assertEqual(list(self.rt.photos.shared), [self.number])
        self.link.session("idle", 0, [])
        self.fake.tick()
        self.assertEqual(self.rt.photos.shared, {})


class PlayerPhotoTest(test_roles.GameCase):
    def test_the_picture_goes_ahead_of_the_command(self):
        store = FakeStore({OWN: jpeg()})
        self.rt.photos = photos.Photos(lambda: store)
        test_roles.ClientTest.become_client(self)
        self.link.take()
        self.fake.execute(photos.COMMAND, CAMERA, arg(OWN))
        (_p, first, picture), (_p, second, command) = self.link.take()
        number = photos.number_for(jpeg(), OWN)
        self.assertEqual((first, second), (proto.CH_CONTROL, proto.CH_COMMAND))
        self.assertEqual(wire.decode_control(picture), dict(message(number, jpeg()), t="photo"))
        self.assertEqual(wire.decode_command(command)[1:], (photos.COMMAND, (CAMERA, arg(number))))
        self.assertEqual(self.fake.executed, [])            # the host makes the photo

    PEERS = test_roles.ClientTest.PEERS

    def test_a_picture_from_the_host(self):
        store = FakeStore()
        self.rt.photos = photos.Photos(lambda: store)
        test_roles.ClientTest.become_client(self)
        number = photos.number_for(jpeg(), OWN)
        self.link.control(0, "photo", **message(number, jpeg()))
        self.fake.tick()
        self.assertEqual(store.pictures, {number: jpeg()})


if __name__ == "__main__":
    unittest.main()
