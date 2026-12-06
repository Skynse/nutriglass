"""Analysis backend for the NutriGlass desktop workspace."""

import os
from pathlib import Path

__version__ = "0.1.0"


def _prepare_matplotlib_cache() -> None:
    """Matplotlib caches fonts on import; point it at a writable directory early."""
    if os.environ.get("MPLCONFIGDIR"):
        return
    root = os.environ.get("NUTRIGLASS_ROOT")
    base = Path(root).expanduser() if root else Path(__file__).resolve().parents[4]
    cache = base / ".cache" / "matplotlib"
    try:
        cache.mkdir(parents=True, exist_ok=True)
        os.environ["MPLCONFIGDIR"] = str(cache)
    except OSError:
        # Fall back to matplotlib's own choice of a temporary directory.
        pass


_prepare_matplotlib_cache()
