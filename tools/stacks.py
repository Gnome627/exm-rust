"""Сэмплер стеков чужого процесса (dbghelp через ctypes): python stacks.py <pid> [раз] [папка pdb]"""
import ctypes as C, ctypes.wintypes as W, sys, time, collections

k32 = C.WinDLL('kernel32', use_last_error=True)
dbg = C.WinDLL('dbghelp', use_last_error=True)

class THREADENTRY32(C.Structure):
    _fields_ = [('dwSize', W.DWORD), ('cntUsage', W.DWORD), ('th32ThreadID', W.DWORD),
                ('th32OwnerProcessID', W.DWORD), ('tpBasePri', W.LONG), ('tpDeltaPri', W.LONG), ('dwFlags', W.DWORD)]

class ADDRESS64(C.Structure):
    _fields_ = [('Offset', C.c_uint64), ('Segment', C.c_uint16), ('Mode', C.c_int)]

class STACKFRAME64(C.Structure):
    _fields_ = [('AddrPC', ADDRESS64), ('AddrReturn', ADDRESS64), ('AddrFrame', ADDRESS64), ('AddrStack', ADDRESS64),
                ('AddrBStore', ADDRESS64), ('FuncTableEntry', C.c_void_p), ('Params', C.c_uint64 * 4), ('Far', W.BOOL),
                ('Virtual', W.BOOL), ('Reserved', C.c_uint64 * 3), ('KdHelp', C.c_byte * 256)]

class SYMBOL_INFO(C.Structure):
    _fields_ = [('SizeOfStruct', W.ULONG), ('TypeIndex', W.ULONG), ('Reserved', C.c_uint64 * 2), ('Index', W.ULONG),
                ('Size', W.ULONG), ('ModBase', C.c_uint64), ('Flags', W.ULONG), ('Value', C.c_uint64),
                ('Address', C.c_uint64), ('Register', W.ULONG), ('Scope', W.ULONG), ('Tag', W.ULONG),
                ('NameLen', W.ULONG), ('MaxNameLen', W.ULONG), ('Name', C.c_char * 1)]

class IMAGEHLP_LINE64(C.Structure):
    _fields_ = [('SizeOfStruct', W.DWORD), ('Key', C.c_void_p), ('LineNumber', W.DWORD), ('FileName', C.c_char_p),
                ('Address', C.c_uint64)]

k32.OpenProcess.restype = W.HANDLE
k32.OpenThread.restype = W.HANDLE
k32.CreateToolhelp32Snapshot.restype = W.HANDLE
dbg.SymFromAddr.argtypes = [W.HANDLE, C.c_uint64, C.POINTER(C.c_uint64), C.c_void_p]
dbg.SymGetLineFromAddr64.argtypes = [W.HANDLE, C.c_uint64, C.POINTER(W.DWORD), C.POINTER(IMAGEHLP_LINE64)]
dbg.SymInitialize.argtypes = [W.HANDLE, C.c_char_p, W.BOOL]
dbg.SymFunctionTableAccess64.restype = C.c_void_p
dbg.SymGetModuleBase64.restype = C.c_uint64
dbg.StackWalk64.argtypes = [W.DWORD, W.HANDLE, W.HANDLE, C.POINTER(STACKFRAME64), C.c_void_p, C.c_void_p, C.c_void_p,
                            C.c_void_p, C.c_void_p]

pid = int(sys.argv[1]); rounds = int(sys.argv[2]) if len(sys.argv) > 2 else 5
path = sys.argv[3].encode() if len(sys.argv) > 3 else None
hp = k32.OpenProcess(0x1F0FFF, False, pid)
assert hp, C.get_last_error()
dbg.SymSetOptions(0x2 | 0x10 | 0x200)  # UNDNAME | LOAD_LINES | DEFERRED
assert dbg.SymInitialize(hp, path, True), C.get_last_error()
FTA = C.cast(dbg.SymFunctionTableAccess64, C.c_void_p)
GMB = C.cast(dbg.SymGetModuleBase64, C.c_void_p)

def threads():
    snap = k32.CreateToolhelp32Snapshot(4, 0)
    te = THREADENTRY32(); te.dwSize = C.sizeof(te); out = []
    ok = k32.Thread32First(snap, C.byref(te))
    while ok:
        if te.th32OwnerProcessID == pid: out.append(te.th32ThreadID)
        ok = k32.Thread32Next(snap, C.byref(te))
    k32.CloseHandle(snap); return out

def name(a):
    buf = C.create_string_buffer(C.sizeof(SYMBOL_INFO) + 1024)
    s = C.cast(buf, C.POINTER(SYMBOL_INFO)).contents
    s.SizeOfStruct = C.sizeof(SYMBOL_INFO); s.MaxNameLen = 1000
    d = C.c_uint64()
    if not dbg.SymFromAddr(hp, a, C.byref(d), buf): return hex(a)
    n = C.string_at(C.addressof(s) + SYMBOL_INFO.Name.offset, s.NameLen).decode(errors='replace')
    ln = IMAGEHLP_LINE64(); ln.SizeOfStruct = C.sizeof(ln); dd = W.DWORD()
    if dbg.SymGetLineFromAddr64(hp, a, C.byref(dd), C.byref(ln)):
        f = ln.FileName.decode(errors='replace').replace('\\', '/').split('/src/')[-1]
        n += f'  [{f}:{ln.LineNumber}]'
    return n

def walk(tid):
    ht = k32.OpenThread(0x1FFFFF, False, tid)
    if not ht: return []
    raw = C.create_string_buffer(1232 + 16)
    ctx = (C.addressof(raw) + 15) & ~15
    C.c_uint32.from_address(ctx + 0x30).value = 0x10000B
    k32.SuspendThread(ht)
    try:
        if not k32.GetThreadContext(ht, C.c_void_p(ctx)): return []
        f = STACKFRAME64()
        f.AddrPC.Offset = C.c_uint64.from_address(ctx + 0xF8).value; f.AddrPC.Mode = 3
        f.AddrFrame.Offset = C.c_uint64.from_address(ctx + 0xA0).value; f.AddrFrame.Mode = 3
        f.AddrStack.Offset = C.c_uint64.from_address(ctx + 0x98).value; f.AddrStack.Mode = 3
        pcs = []
        while len(pcs) < 60 and dbg.StackWalk64(0x8664, hp, ht, C.byref(f), C.c_void_p(ctx), None, FTA, GMB, None):
            if not f.AddrPC.Offset: break
            pcs.append(f.AddrPC.Offset)
    finally:
        k32.ResumeThread(ht); k32.CloseHandle(ht)
    return pcs

tops = collections.Counter()
for r in range(rounds):
    for tid in threads():
        pcs = walk(tid)
        names = [name(a) for a in pcs]
        if not any('exm' in n for n in names): continue
        print(f'--- раз {r} поток {tid}')
        for n in names[:40]: print('   ', n)
    time.sleep(0.3)
