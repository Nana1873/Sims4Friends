"""The language of the texts players see in the game. The code holds the
English text; lang_de.GERMAN maps each one to its German translation.

    tr("%s is ready.") % name          the text in the player's language
    wire("Not enough money")           always English: for another player's
                                       mod, which shows it with received()
    Text("%s is ready.", name)         both at once: english() for the log,
                                       local() for the player

Log lines are English only and do not belong here. The language comes from
sims4friends.json, written by the launcher (Link reads it). Nothing here may
raise: whatever goes wrong, the English text is shown.
"""
import re

try:
    from .lang_de import GERMAN
except Exception:    # never let a broken translation stop the mod
    GERMAN = {}

ENGLISH = "en"
GERMAN_CODE = "de"

# printf placeholders as the mod uses them: %s, %d, %r, %+d, %.1f ...; %% is a plain percent sign
PLACEHOLDER = re.compile(r"%(?:%|[-+ #0]*\d*(?:\.\d+)?[sdrfiu])")
_NUMBER = {"d": r"[-+]?\d+", "i": r"[-+]?\d+", "u": r"\d+", "f": r"[-+]?\d+(?:\.\d+)?"}

_language = ENGLISH


def set_language(code):
    """`de` (also `de-DE`, `de_AT.UTF-8` ...) is German; anything else, empty or missing is English."""
    global _language
    try:
        first = re.split(r"[-_.]", str(code or "").strip().lower())[0]
        _language = GERMAN_CODE if first == GERMAN_CODE else ENGLISH
    except Exception:
        _language = ENGLISH


def language():
    return _language


def tr(text):
    """The translation of `text`, or `text` itself."""
    if _language != GERMAN_CODE:
        return text
    try:
        return GERMAN.get(text, text)
    except Exception:
        return text


def wire(text):
    """Marks a text that goes to another player in English; it has a German entry for received()."""
    return text


def placeholders(template):
    """The placeholders of a template in order, without %%."""
    return [p for p in PLACEHOLDER.findall(template) if p != "%%"]


def _parts(template):
    """[(is_placeholder, text)]: the plain pieces (%% resolved) and the placeholders."""
    out = []
    plain = ""
    at = 0
    for found in PLACEHOLDER.finditer(template):
        plain += template[at:found.start()]
        at = found.end()
        if found.group() == "%%":
            plain += "%"
            continue
        if plain:
            out.append((False, plain))
            plain = ""
        out.append((True, found.group()))
    plain += template[at:]
    if plain:
        out.append((False, plain))
    return out


def _fits(placeholder, value):
    pattern = _NUMBER.get(placeholder[-1])
    return pattern is None or re.match(pattern + r"\Z", value) is not None


def _values(template, text):
    """The values of a template's placeholders in `text`, if `text` was made from it; else None."""
    parts = _parts(template)
    found = []
    rest = text
    open_ = None
    for index, (is_arg, piece) in enumerate(parts):
        if is_arg:
            if open_ is not None:
                return None      # two placeholders in a row cannot be told apart
            open_ = piece
            continue
        if open_ is None:
            if not rest.startswith(piece):
                return None
            at = 0
        elif index == len(parts) - 1:
            if not rest.endswith(piece):
                return None
            at = len(rest) - len(piece)
        else:
            at = rest.find(piece)
            if at < 0:
                return None
        if open_ is not None:
            if not _fits(open_, rest[:at]):
                return None
            found.append(rest[:at])
            open_ = None
        rest = rest[at + len(piece):]
    if open_ is not None:
        if not _fits(open_, rest):
            return None
        found.append(rest)
    elif rest:
        return None
    return found


def _fill(template, values):
    """`template` with its placeholders replaced by the (already formatted) values, in order."""
    out = []
    values = list(values)
    for is_arg, piece in _parts(template):
        out.append((values.pop(0) if values else "") if is_arg else piece)
    return "".join(out)


def _literal(template):
    return sum(len(piece.strip()) for is_arg, piece in _parts(template) if not is_arg)


def received(text):
    """A text another player's mod or launcher sent in English, in the
    language here. Values that are texts themselves are translated too.
    Unknown texts stay as they are."""
    try:
        if _language != GERMAN_CODE or not text:
            return text
        exact = GERMAN.get(text)
        if exact is not None:
            return exact
        best = None
        for template, german in GERMAN.items():
            if "%" not in template:
                continue
            literal = _literal(template)
            if literal < 4 or not placeholders(template):
                continue
            if best is not None and (literal, template) <= best[:2]:
                continue
            values = _values(template, text)
            if values is not None:
                best = (literal, template, german, values)
        if best is None:
            return text
        return _fill(best[2], [received(value) for value in best[3]])
    except Exception:
        return text


def english(value):
    return value.english() if isinstance(value, Text) else value


def local(value):
    return value.local() if isinstance(value, Text) else value


class Text(object):
    """An English template with its values. english() is for the log,
    local() for the player; values may be Texts themselves."""
    __slots__ = ("template", "args")

    def __init__(self, template, *args):
        self.template = template
        self.args = args

    def english(self):
        if not self.args:
            return self.template
        try:
            return self.template % tuple(english(a) for a in self.args)
        except Exception:
            return self.template

    def local(self):
        try:
            if not self.args:
                return tr(self.template)
            return tr(self.template) % tuple(local(a) for a in self.args)
        except Exception:
            return self.english()

    def __str__(self):
        return self.english()

    def __repr__(self):
        return "Text(%r)" % self.english()


class Received(Text):
    """A text that came in English from another player: shown with received()."""
    __slots__ = ()

    def __init__(self, text):
        Text.__init__(self, str(text))

    def local(self):
        return received(self.template)


class Plain(Text):
    """A text that is shown as it is (chat, names)."""
    __slots__ = ()

    def __init__(self, text):
        Text.__init__(self, str(text))

    def local(self):
        return self.template


class Joined(Text):
    """Texts (or plain strings) joined with a separator."""
    __slots__ = ()

    def __init__(self, separator, items):
        Text.__init__(self, separator, *items)

    def english(self):
        return self.template.join(str(english(item)) for item in self.args)

    def local(self):
        return self.template.join(str(local(item)) for item in self.args)
