#!/usr/bin/env python3
"""Read the ARM kernel banner and embedded config from the reviewed Kindle boot FITs."""

import argparse
import ctypes
import json
from pathlib import Path
import re
import struct
import zlib


MAX_FIT = 32 * 1024 * 1024
MAX_IMAGE = 64 * 1024 * 1024
MAX_CONFIG = 512 * 1024
BLOCK = 256 * 1024
LZO = b'\x89LZO\0\r\n\x1a\n'
FLAGS = ('CONFIG_INPUT_EVDEV', 'CONFIG_LAB126', 'CONFIG_PREEMPT', 'CONFIG_PREEMPT_RCU',
         'CONFIG_TREE_RCU', 'CONFIG_TREE_SRCU', 'CONFIG_HZ', 'CONFIG_NO_HZ_IDLE',
         'CONFIG_RCU_TRACE', 'CONFIG_TREE_RCU_TRACE', 'CONFIG_IKCONFIG', 'CONFIG_KALLSYMS',
         'CONFIG_KPROBES', 'CONFIG_TRACING', 'CONFIG_EVENT_TRACING', 'CONFIG_FTRACE_SYSCALLS',
         'CONFIG_FUNCTION_TRACER', 'CONFIG_FUNCTION_GRAPH_TRACER')


def require(ok, message):
    if not ok:
        raise ValueError(message)


def arm_kernel(fit):
    require(40 <= len(fit) <= MAX_FIT, 'Unexpected boot FIT size')
    magic, size, offset, strings, _, version, _, _, strings_size, structure_size = struct.unpack_from('>10I', fit)
    end, strings_end = offset + structure_size, strings + strings_size
    require(magic == 0xd00dfeed and version == 17 and 40 <= offset < end <= strings <= strings_end <= size <= len(fit),
            'Unexpected boot FIT header')
    stack, fields = [], {}
    seen_end = False
    while offset + 4 <= end:
        token, = struct.unpack_from('>I', fit, offset)
        offset += 4
        if token == 1:
            zero = fit.index(0, offset, end)
            stack.append(fit[offset:zero])
            offset = (zero + 4) & ~3
        elif token == 2:
            require(stack, 'Unmatched FIT node end')
            stack.pop()
        elif token == 3:
            require(offset + 8 <= end, 'Truncated FIT property')
            length, name_offset = struct.unpack_from('>2I', fit, offset)
            offset += 8
            require(offset + length <= end and name_offset < strings_size, 'Unexpected FIT property bounds')
            name_end = fit.index(0, strings + name_offset, strings_end)
            name = fit[strings + name_offset:name_end]
            if stack == [b'', b'images', b'kernel'] and name in (b'data', b'type', b'arch', b'compression'):
                require(name not in fields, 'Repeated FIT kernel field')
                fields[name] = fit[offset:offset + length]
            offset = (offset + length + 3) & ~3
        elif token == 9:
            require(not stack, 'Incomplete FIT tree')
            seen_end = True
            break
        else:
            require(token == 4, 'Unknown FIT token')
    require(seen_end and fields.get(b'type') == b'kernel\0' and fields.get(b'arch') == b'arm\0'
            and fields.get(b'compression') == b'none\0' and fields.get(b'data', b'')[36:40] == b'\x18\x28\x6f\x01',
            'Expected an inline ARM zImage kernel')
    return fields[b'data']


def lzo_image(data):
    # This is the kernel's bounded lzop block format (unlzo), not an arbitrary
    # executable or unpacked filesystem. The stub can contain a false magic.
    candidates = [m.start() for m in re.finditer(re.escape(LZO), data[:65536])
                  if data[m.start() + 9:m.start() + 10] == b'\x10']
    require(len(candidates) == 1, 'Expected one modern lzop stream in the ARM stub')
    start, = candidates
    version, = struct.unpack_from('>H', data, start + 9)
    flags, = struct.unpack_from('>I', data, start + 17)
    require(0x0940 <= version <= 0x2000 and not flags & 0x800, 'Unsupported lzop version or filter')
    offset = start + 33
    require(offset < len(data), 'Truncated lzop header')
    filename_size = data[offset]
    offset += 1 + filename_size + 4
    lib = ctypes.CDLL('liblzo2.so.2')
    decode = lib.lzo1x_decompress_safe
    decode.argtypes = [ctypes.c_void_p, ctypes.c_size_t, ctypes.c_void_p,
                       ctypes.POINTER(ctypes.c_size_t), ctypes.c_void_p]
    decode.restype = ctypes.c_int
    image = bytearray()
    while True:
        require(offset + 4 <= len(data), 'Missing lzop stream end')
        wanted, = struct.unpack_from('>I', data, offset)
        offset += 4
        if wanted == 0:
            break
        require(wanted <= BLOCK and len(image) + wanted <= MAX_IMAGE and offset + 8 <= len(data),
                'Unexpected kernel block size')
        size, = struct.unpack_from('>I', data, offset)
        offset += 8  # lzop source size and the checksum field skipped by unlzo
        require(0 < size <= wanted and offset + size <= len(data), 'Truncated kernel LZO block')
        block = data[offset:offset + size]
        if size == wanted:
            image.extend(block)
        else:
            buffer = ctypes.create_string_buffer(wanted)
            length = ctypes.c_size_t(wanted)
            require(decode(block, size, buffer, ctypes.byref(length), None) == 0 and length.value == wanted,
                    'LZO block decode failed')
            image.extend(buffer.raw)
        offset += size
    require(len(image) > 1024 * 1024, 'Unexpectedly small kernel Image')
    return bytes(image)


def match_disk_prefix(path, fit):
    """Check the named GPT kernel partition in a bounded read-only disk prefix."""
    with path.open('rb') as disk:
        data = disk.read(MAX_FIT + 1)
    require(1024 <= len(data) <= MAX_FIT and data[512:520] == b'EFI PART', 'Unexpected GPT disk prefix')
    table_lba, entries, entry_size = struct.unpack_from('<QII', data, 512 + 72)
    require(2 <= table_lba <= 64 and 0 < entries <= 128 and entry_size == 128
            and table_lba * 512 + entries * entry_size <= len(data), 'Unexpected GPT entry bounds')
    kernel = []
    for i in range(entries):
        start = table_lba * 512 + i * entry_size
        row = data[start:start + entry_size]
        if row[:16] != bytes(16) and row[56:128].decode('utf-16-le').rstrip('\0') == 'kernel':
            kernel.append(struct.unpack_from('<QQ', row, 32))
    require(len(kernel) == 1, 'Expected one GPT kernel partition')
    (first, last), = kernel
    start = first * 512
    require(table_lba * 512 + entries * entry_size <= start and first <= last
            and start + len(fit) <= min(len(data), (last + 1) * 512), 'Kernel partition does not fit the disk prefix')
    require(data[start:start + len(fit)] == fit, 'Guest kernel partition differs from the inspected FIT')


def inspect(path, disk_prefix=None):
    with path.open('rb') as binary:
        fit = binary.read(MAX_FIT + 1)
    kernel = arm_kernel(fit)
    if disk_prefix is not None:
        match_disk_prefix(disk_prefix, fit)
    image = lzo_image(kernel)
    banners = set(re.findall(rb'Linux version [^\x00\n]{16,220}', image))
    require(len(banners) == 1, 'Missing or ambiguous kernel version banner')
    config = re.findall(rb'IKCFG_ST(\x1f\x8b.*?)IKCFG_ED', image, re.S)
    require(len(config) == 1, 'Missing or ambiguous embedded config')
    decompress = zlib.decompressobj(wbits=31)
    text = decompress.decompress(config[0], MAX_CONFIG + 1)
    require(decompress.eof and len(text) <= MAX_CONFIG and not decompress.unused_data, 'Invalid embedded config stream')
    require(text.startswith(b'#\n# Automatically generated file'), 'Unexpected kernel configuration')
    settings = {key: value for key, value in re.findall(r'^(CONFIG_[A-Z0-9_]+)=([^\n]+)$', text.decode('ascii'), re.M)}
    require(settings.get('CONFIG_INPUT_EVDEV') == 'y', 'Expected built-in evdev')
    return {'kernel_banner': banners.pop().decode('ascii'), 'arm_zimage_bytes': len(kernel),
            'expanded_image_bytes': len(image),
            'config': {key: settings.get(key, 'unset') for key in FLAGS}}


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('boot_fit', type=Path)
    parser.add_argument('--disk-prefix', type=Path, help='Optional read-only raw prefix of a shut-down guest disk')
    args = parser.parse_args()
    try:
        print(json.dumps(inspect(args.boot_fit, args.disk_prefix), indent=2))
    except (OSError, ValueError, struct.error, zlib.error, IndexError) as error:
        parser.error(str(error))
