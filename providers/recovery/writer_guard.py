"""Temporarily exclude unprivileged writers from one Linux library directory.

The caller holds the shared stack flock throughout both entry points. Library
and state have trusted, fixed mount paths. State must be private and durable.
The guarded processes must lack root's permission and ownership capabilities.
"""
import json
import os
import stat
import sys
from contextlib import ExitStack, contextmanager
from pathlib import Path


_DIRECTORY = os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW
_INTENT = "writer-guard.json"
_TEMP = "writer-guard.tmp"
_LIMIT = 65536
_WRITE = 0o222
# Linux CAP_CHOWN, CAP_DAC_OVERRIDE, CAP_FOWNER, and CAP_FSETID.
_GUARD_CAPS = 0x1B


def _require(condition):
    if not condition:
        raise ValueError("unconfirmed library writer exclusion")


def _parts(relative):
    _require(type(relative) is str and len(os.fsencode(relative)) <= 4096)
    parts = relative.split("/")
    _require(2 <= len(parts) <= 64 and parts[0] in ("movies", "series"))
    _require(all(part not in ("", ".", "..") and "\\" not in part and "\0" not in part
                 and len(os.fsencode(part)) <= 255 for part in parts))
    _require(Path(parts[-1]).suffix.lower() in (".mkv", ".mp4"))
    return parts[:-1]


def _directory(stack, name, parent=None):
    fd = os.open(name, _DIRECTORY, dir_fd=parent)
    stack.callback(os.close, fd)
    return fd


def _state(stack, path):
    _require(sys.platform == "linux" and os.geteuid() == 0)
    fd = _directory(stack, path)
    info = os.fstat(fd)
    _require(info.st_uid == 0 and stat.S_IMODE(info.st_mode) == 0o700)
    return fd


def _check_capabilities():
    with open("/proc/self/status", encoding="ascii") as info:
        effective = next(int(line.split()[1], 16) for line in info if line.startswith("CapEff:"))
    _require((effective & _GUARD_CAPS) == _GUARD_CAPS)


def _mount(fd):
    with open(f"/proc/self/fdinfo/{fd}", encoding="ascii") as info:
        return next(line.split()[1] for line in info if line.startswith("mnt_id:"))


def _record(fd):
    info = os.fstat(fd)
    return [info.st_dev, info.st_ino, info.st_uid, info.st_gid, stat.S_IMODE(info.st_mode)]


def _locked(mode):
    return mode & ~_WRITE


def _verify(fd, record, uid, mode):
    _require(_record(fd) == [*record[:2], uid, record[3], mode])


def _change_mode(fd, record, mode):
    os.fchmod(fd, mode)
    _verify(fd, record, 0, mode)
    os.fsync(fd)


def _read_intent(fd):
    try:
        stream = os.open(_INTENT, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK, dir_fd=fd)
    except FileNotFoundError:
        return None
    with os.fdopen(stream, "rb") as file:
        info = os.fstat(file.fileno())
        _require(stat.S_ISREG(info.st_mode) and info.st_nlink == 1 and
                 info.st_uid == 0 and stat.S_IMODE(info.st_mode) == 0o600)
        raw = file.read(_LIMIT + 1)
    _require(len(raw) <= _LIMIT)
    intent = json.loads(raw)
    _require(type(intent) is dict and set(intent) == {"relative", "directories"})
    parts = _parts(intent["relative"])
    records = intent["directories"]
    _require(type(records) is list and 1 <= len(records) <= len(parts) + 1)
    for record in records:
        _require(type(record) is list and len(record) == 5 and
                 all(type(value) is int and value >= 0 for value in record) and record[4] <= 0o7777)
    return intent


def _remove(fd, name):
    try:
        os.unlink(name, dir_fd=fd)
    except FileNotFoundError:
        pass
    os.fsync(fd)


def _write_intent(fd, intent):
    _remove(fd, _TEMP)
    stream = os.open(_TEMP, os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW,
                     0o600, dir_fd=fd)
    with os.fdopen(stream, "w", encoding="ascii") as file:
        json.dump(intent, file, ensure_ascii=True)
        file.flush()
        os.fsync(file.fileno())
    os.replace(_TEMP, _INTENT, src_dir_fd=fd, dst_dir_fd=fd)
    os.fsync(fd)


def _guard_modes(mode):
    modes = {mode, _locked(mode), mode | stat.S_ISVTX}
    return modes | {value & ~(stat.S_ISUID | stat.S_ISGID) for value in modes}


def _restore(fd, record):
    current = _record(fd)
    _require(current[:2] == record[:2] and current[3] == record[3])
    original_uid, original_mode = record[2], record[4]
    # The original owner may have changed its mode before the first chown
    # or after the last chown. Once ownership is back, it controls its mode.
    if original_uid != 0 and current[2] == original_uid:
        return
    _require(current[2] == 0 and current[4] in _guard_modes(original_mode))
    _change_mode(fd, record, original_mode)
    if original_uid != 0:
        os.fchown(fd, original_uid, -1)
        _verify(fd, record, original_uid, original_mode)
        os.fsync(fd)


def _recover(library, state):
    intent = _read_intent(state)
    if intent is None:
        _remove(state, _TEMP)
        return
    records = intent["directories"]
    names = _parts(intent["relative"])
    with ExitStack() as stack:
        root = _directory(stack, library)
        mount = _mount(root)
        directories = [root]
        for name in names[:len(records) - 1]:
            parent = directories[-1]
            record = records[len(directories) - 1]
            current = _record(parent)
            _require(current[:2] == record[:2] and current[2:4] == [0, record[3]] and
                     current[4] in _guard_modes(record[4]))
            # Keep the child name stable across restoring and retiring its intent.
            _change_mode(parent, record, _locked(record[4]))
            child = _directory(stack, name, parent)
            _require(_mount(child) == mount)
            directories.append(child)
        for fd in reversed(directories):
            _restore(fd, records[-1])
            records.pop()
            if records:
                _write_intent(state, intent)
            else:
                _remove(state, _INTENT)
    _remove(state, _TEMP)


def recover(library: Path, state: Path):
    """Restore permission changes from an interrupted guard before serving requests."""
    with ExitStack() as stack:
        _recover(library, _state(stack, state))


@contextmanager
def protect(library: Path, relative: str, state: Path):
    """Yield the protected media parent descriptor, restoring permissions on exit."""
    names = _parts(relative)
    _require(sys.platform == "linux" and os.geteuid() == 0)
    _check_capabilities()
    with ExitStack() as stack:
        state_fd = _state(stack, state)
        _require(_read_intent(state_fd) is None)
        root = _directory(stack, library)
        mount = _mount(root)
        records = []
        intent = {"relative": relative, "directories": records}
        fd = root
        try:
            for index in range(len(names) + 1):
                _require(_mount(fd) == mount)
                record = _record(fd)
                records.append(record)
                _write_intent(state_fd, intent)
                os.fchown(fd, 0, -1)
                _change_mode(fd, record, _locked(record[4]))
                if index:
                    # Only allow writes beside the child once it is root-owned.
                    parent = records[-2]
                    _change_mode(previous, parent, parent[4] | stat.S_ISVTX)
                if index < len(names):
                    previous = fd
                    fd = _directory(stack, names[index], previous)
            yield fd
        finally:
            _recover(library, state_fd)
