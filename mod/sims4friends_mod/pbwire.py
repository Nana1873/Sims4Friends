"""Minimal protobuf wire-format helpers (no dependency on the game's protobuf).

Used to drop per-player operations from a ViewUpdate and to build a
SET_SIM_ACTIVE update. Field numbers are from the game's descriptors
(docs/GAME_API.md 2.3):

  ViewUpdate      { repeated ViewUpdateEntry entries = 1; }
  ViewUpdateEntry { OperationChannel primary_channel = 1; OperationList operation_list = 2; }
  OperationChannel{ ManagerObjectId id = 1; fixed32 mask = 2; }
  ManagerObjectId { ManagerIds manager_id = 1; uint64 object_id = 2; }
  OperationList   { repeated Operation operations = 1; }
  Operation       { Type type = 1; bytes data = 2; ... }
  UpdateClientActiveSim { uint64 active_sim_id = 1; }
"""

WT_VARINT = 0
WT_FIXED64 = 1
WT_BYTES = 2
WT_FIXED32 = 5

MGR_OBJECT = 1
MGR_CLIENT = 4
# DistributorOps operation types whose contents the mod reads (testchannel.Shown says what is in them).
OBJECT_DELETE, SET_LOCATION, OBJECT_CREATE, SET_MONEY = 1, 3, 41, 71


class WireError(Exception):
    pass


def read_varint(buf, pos):
    result = 0
    shift = 0
    while True:
        if pos >= len(buf):
            raise WireError("truncated varint")
        byte = buf[pos]
        pos += 1
        result |= (byte & 0x7F) << shift
        if not byte & 0x80:
            return result, pos
        shift += 7
        if shift > 63:
            raise WireError("varint too long")


def write_varint(value):
    value &= 0xFFFFFFFFFFFFFFFF
    out = bytearray()
    while True:
        byte = value & 0x7F
        value >>= 7
        if value:
            out.append(byte | 0x80)
        else:
            out.append(byte)
            return bytes(out)


def fields(buf):
    """Yields (field_number, wire_type, value, start, end) for one message.

    value is an int for varints, a bytes slice otherwise; start/end delimit
    the whole field including its tag.
    """
    pos = 0
    size = len(buf)
    while pos < size:
        start = pos
        key, pos = read_varint(buf, pos)
        number, wire_type = key >> 3, key & 7
        if wire_type == WT_VARINT:
            value, pos = read_varint(buf, pos)
        elif wire_type == WT_BYTES:
            length, pos = read_varint(buf, pos)
            if pos + length > size:
                raise WireError("truncated field")
            value = buf[pos:pos + length]
            pos += length
        elif wire_type == WT_FIXED64:
            value = buf[pos:pos + 8]
            pos += 8
        elif wire_type == WT_FIXED32:
            value = buf[pos:pos + 4]
            pos += 4
        else:
            raise WireError("unsupported wire type %d" % wire_type)
        if pos > size:
            raise WireError("truncated field")
        yield number, wire_type, value, start, pos


def tag(number, wire_type):
    return write_varint((number << 3) | wire_type)


def bytes_field(number, payload):
    return tag(number, WT_BYTES) + write_varint(len(payload)) + bytes(payload)


def fixed64_field(number, value):
    return tag(number, 1) + int(value).to_bytes(8, "little")


def varint_field(number, value):
    return tag(number, WT_VARINT) + write_varint(value)


def operation_type(op_bytes):
    for number, wire_type, value, _s, _e in fields(op_bytes):
        if number == 1 and wire_type == WT_VARINT:
            return value
    return 0


def view_update_op_types(data):
    """All operation types in a ViewUpdate, in order (diagnostics/tests)."""
    return [operation_type(op) for op, _entry in view_update_operations(data)]


def view_update_operations(data):
    """Yields (operation, entry) for all operations in a ViewUpdate, in order."""
    for n1, w1, entry, _s, _e in fields(data):
        if n1 != 1 or w1 != WT_BYTES:
            continue
        for n2, w2, oplist, _s2, _e2 in fields(entry):
            if n2 != 2 or w2 != WT_BYTES:
                continue
            for n3, w3, op, _s3, _e3 in fields(oplist):
                if n3 == 1 and w3 == WT_BYTES:
                    yield op, entry


def filter_view_update(data, drop_types):
    """Removes operations whose type is in drop_types (see filter_operations)."""
    return filter_operations(data, lambda op: operation_type(op) not in drop_types)


def filter_operations(data, keep):
    """Keeps the operations for which keep(operation bytes) is true; keep is
    asked once per operation, in the order of view_update_operations.

    Returns (new_bytes, dropped_count). Order of everything kept is
    unchanged; entries left without operations are removed. If nothing is
    dropped the original object is returned. Raises WireError on input that
    is not a well-formed ViewUpdate (callers then forward it unmodified).
    """
    data = bytes(data)
    dropped = 0
    out = []
    for n1, w1, entry, s1, e1 in fields(data):
        if n1 != 1 or w1 != WT_BYTES:
            out.append(data[s1:e1])
            continue
        entry_out = []
        ops_left = 0
        entry_dropped = 0
        for n2, w2, oplist, s2, e2 in fields(entry):
            if n2 != 2 or w2 != WT_BYTES:
                entry_out.append(entry[s2:e2])
                continue
            list_out = []
            for n3, w3, op, s3, e3 in fields(oplist):
                if n3 == 1 and w3 == WT_BYTES and not keep(op):
                    entry_dropped += 1
                    continue
                if n3 == 1:
                    ops_left += 1
                list_out.append(oplist[s3:e3])
            entry_out.append(bytes_field(2, b"".join(list_out)))
        if not entry_dropped:
            out.append(data[s1:e1])
            continue
        dropped += entry_dropped
        if ops_left:
            out.append(bytes_field(1, b"".join(entry_out)))
    if not dropped:
        return data, 0
    return b"".join(out), dropped


def _rebuild(buf, number, change):
    """buf with every bytes field `number` replaced by change(value)."""
    out = []
    for n, w, value, start, end in fields(buf):
        out.append(bytes_field(n, change(value)) if n == number and w == WT_BYTES else buf[start:end])
    return b"".join(out)


def rewrite_operations(data, op_type, change):
    """A ViewUpdate in which the data of every operation of type op_type went
    through change(bytes) -> bytes. Everything else and the order stay."""
    def operation(op):
        return _rebuild(op, 2, change) if operation_type(op) == op_type else op
    return _rebuild(bytes(data), 1, lambda entry: _rebuild(
        entry, 2, lambda oplist: _rebuild(oplist, 1, operation)))


def replace_varints(buf, values):
    """buf with the varint fields in values {number: value} set to these."""
    missing = dict(values)
    out = []
    for n, _w, _v, start, end in fields(buf):
        if n not in values:
            out.append(buf[start:end])
        elif n in missing:
            out.append(varint_field(n, missing.pop(n)))
    out.extend(varint_field(n, value) for n, value in sorted(missing.items()))
    return b"".join(out)


def entry_target(entry):
    """(manager, object) a ViewUpdate entry is about (channel = 1, in it manager = 1 / object = 2); None for
    what is missing. SEEN IN THE GAME (16.12.): the recorded OBJECT_CREATE of a bought armchair carries it there,
    manager 1; (17.12.) the household's SET_MONEY has manager 7."""
    manager = obj_id = None
    for number, wire_type, value, _s, _e in fields(entry):
        if number == 1 and wire_type == WT_BYTES:
            for number2, wire_type2, value2, _a, _b in fields(value):
                if number2 == 1 and wire_type2 == WT_BYTES:
                    for number3, _w3, value3, _x, _y in fields(value2):
                        if number3 == 1:
                            manager = value3
                        elif number3 == 2:
                            obj_id = value3
                    return manager, obj_id
    return manager, obj_id


def entry_object_id(entry):
    """The object a ViewUpdate entry is about, or None."""
    return entry_target(entry)[1]


def build_view_update(manager_id, object_id, op_type, op_data):
    """A ViewUpdate with one entry holding one operation."""
    channel_id = varint_field(1, manager_id) + varint_field(2, object_id)
    channel = bytes_field(1, channel_id)
    operation = varint_field(1, op_type) + bytes_field(2, op_data)
    entry = bytes_field(1, channel) + bytes_field(2, bytes_field(1, operation))
    return bytes_field(1, entry)


def build_set_sim_active(client_id, sim_id, op_type=21):
    """ViewUpdate carrying UpdateClientActiveSim for the client object."""
    return build_view_update(MGR_CLIENT, client_id, op_type, varint_field(1, sim_id))
