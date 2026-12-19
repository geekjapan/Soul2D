import ctypes as c
from ctypes.util import find_library
import json
import os
from pathlib import Path
import ssl
import sys
from urllib.parse import urlsplit

Pointer, Int, String = c.c_void_p, c.c_int, c.c_char_p
Ref = c.POINTER(Pointer)
SUPPORTED = (62,61,60,59)


class AVIOContext(c.Structure):
    _fields_ = [("av_class", Pointer), ("buffer", Pointer), ("buffer_size", Int),
                ("buf_ptr", Pointer), ("buf_end", Pointer), ("opaque", Pointer),
                ("read_packet", Pointer), ("write_packet", Pointer), ("seek", Pointer),
                ("pos", c.c_int64), ("eof_reached", Int), ("error", Int)]


def load(name, versions):
    if os.name == "nt":
        for folder in os.get_exec_path():
            for version in versions:
                path = Path(folder)/f"{name}-{version}.dll"
                if path.is_absolute() and path.is_file():
                    return c.CDLL(str(path))
    path = find_library(name)
    if not path:
        raise OSError
    return c.CDLL(path)


def bind(library, name, result, *params):
    function = getattr(library, name)
    function.argtypes = params
    function.restype = result
    return function


def transmit(source):
    config = json.loads(source.readline(8192))
    server = config["server"]
    target = urlsplit(server)
    fmt = load("avformat", SUPPORTED)
    major = bind(fmt, "avformat_version", c.c_uint)() >> 16
    if major not in SUPPORTED:
        return 2
    util = load("avutil", [major-2])
    if bind(util, "avutil_version", c.c_uint)() >> 16 != major-2:
        return 2
    bind(util, "av_log_set_level", None, Int)(-8)
    if bind(fmt, "avformat_network_init", Int)() < 0:
        return 2
    insert = bind(util, "av_dict_set", Int, Ref, String, String, Int)
    count = bind(util, "av_dict_count", Int, Pointer)
    free = bind(util, "av_dict_free", None, Ref)
    connect = bind(fmt, "avio_open2", Int, Ref, String, Int, Pointer, Ref)
    write = bind(fmt, "avio_write", None, Pointer, String, Int)
    flush = bind(fmt, "avio_flush", None, Pointer)
    close = bind(fmt, "avio_closep", Int, Ref)
    options = {"rtmp_playpath":config["key"], "rw_timeout":"4000000"}
    if target.scheme == "rtmps":
        build = bind(fmt, "avformat_configuration", String)()
        if b"--enable-openssl" in build or b"--enable-librtmp" in build:
            return 3
        options.update(tls_verify="1",verifyhost=target.hostname)
        ca_file = ssl.get_default_verify_paths().cafile
        if ca_file:
            options["ca_file"] = ca_file
    opts, io = Pointer(), Pointer()
    try:
        for key, value in options.items():
            if insert(c.byref(opts),key.encode(),value.encode(),0)<0:
                return 2
        if connect(c.byref(io),(server+"/_").encode(),2,None,c.byref(opts))<0:
            return 1
        if count(opts):
            close(c.byref(io))
            return 2
    finally:
        free(c.byref(opts))
    header = c.cast(io,c.POINTER(AVIOContext))
    total = 0
    try:
        while chunk := source.read1(32768):
            write(io,chunk,len(chunk))
            flush(io)
            if header.contents.error < 0:
                return 1
            total += len(chunk)
            print(total,flush=True)
    finally:
        result = close(c.byref(io))
    return int(result<0)


if __name__ == "__main__":
    try:
        sys.exit(transmit(sys.stdin.buffer))
    except (AttributeError, OSError, ValueError, TypeError, KeyError):
        sys.exit(2)
