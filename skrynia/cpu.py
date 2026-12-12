"""Leave the computer usable while the archive works (user, 2026-12-08: "never load the CPU to 100 %,
keep at least ~10 % free — otherwise nothing works").

Two things together:
- fewer threads: background work (CLIP, numpy, the vision model's CPU part) uses about SHARE % of the
  logical cores and always leaves at least one free;
- lower priority: the archive's process runs "below normal", so whatever the user does on the computer
  gets the processor first; the archive takes what is left (it is slower then, never the user).

SKRYNIA_CPU=70 (percent) changes the share; set before start.
"""

import os

SHARE_DEFAULT = 90


def share() -> int:
    try:
        v = int(os.environ.get("SKRYNIA_CPU", SHARE_DEFAULT))
    except ValueError:
        v = SHARE_DEFAULT
    return min(100, max(10, v))


def threads() -> int:
    """Worker threads for heavy libraries: SHARE % of the logical cores, at least 1, never all of them."""
    n = os.cpu_count() or 2
    return max(1, min(n - 1, int(n * share() / 100)))


def ollama_threads() -> int:
    """CPU threads for the vision model (Ollama). Ollama by default takes every PHYSICAL core; logical
    cores are usually twice as many (hyper-threading), so leave one physical core free."""
    n = os.cpu_count() or 2
    phys = max(1, n // 2) if n >= 4 else n
    return max(1, phys - 1)


def setup(lower: bool = True) -> None:
    """Call once at start, BEFORE numpy / torch are imported (their thread pools read these variables).
    The page (serve) keeps normal priority — it must answer clicks at once; the background work runs in
    its own process at low priority (web.serve starts it)."""
    t = str(threads())
    for var in ("OMP_NUM_THREADS", "OPENBLAS_NUM_THREADS", "MKL_NUM_THREADS", "NUMEXPR_NUM_THREADS",
                "VECLIB_MAXIMUM_THREADS"):
        os.environ.setdefault(var, t)
    if lower:
        lower_priority()


def alive(pid: int) -> bool:
    """Is the process still running (the page that started the background worker)."""
    try:
        if os.name == "nt":
            import ctypes
            k = ctypes.windll.kernel32
            h = k.OpenProcess(0x1000, False, pid)          # PROCESS_QUERY_LIMITED_INFORMATION
            if not h:
                return False
            code = ctypes.c_ulong()
            k.GetExitCodeProcess(h, ctypes.byref(code))
            k.CloseHandle(h)
            return code.value == 259                       # STILL_ACTIVE
        os.kill(pid, 0)
        return True
    except OSError:
        return False


def lower_priority() -> None:
    try:
        if os.name == "nt":
            import ctypes
            BELOW_NORMAL = 0x00004000
            k = ctypes.windll.kernel32
            k.SetPriorityClass(k.GetCurrentProcess(), BELOW_NORMAL)
        else:
            os.nice(5)
    except Exception:
        pass                                   # not allowed here — work at normal priority


def torch_threads(torch) -> None:
    try:
        torch.set_num_threads(threads())
        torch.set_num_interop_threads(1)
    except RuntimeError:
        pass                                   # interop threads can be set only once, before any work
