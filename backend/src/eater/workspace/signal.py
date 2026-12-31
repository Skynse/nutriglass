"""Jaw-sensor filtering, peak detection and chew-window features."""

from __future__ import annotations

import json
from pathlib import Path

import numpy as np
import pandas as pd

from .sessions import SessionData, load_session, relative_seconds


def _downsample(x: np.ndarray, y: np.ndarray, limit: int = 4000):
    if len(x) <= limit:
        return x, y
    idx = np.linspace(0, len(x) - 1, limit).astype(int)
    return x[idx], y[idx]


def analyze_session(
    path: str | Path,
    params: dict | None = None,
    progress=None,
    should_stop=None,
) -> dict:
    params = params or {}
    progress = progress or (lambda pct, message: None)
    should_stop = should_stop or (lambda: False)
    progress(2.0, "loading session")
    session = load_session(path)
    sensor = session.sensor
    if sensor.empty:
        raise ValueError("session has no sensor data")
    if len(sensor) < 10:
        raise ValueError("session has too few sensor samples")

    from scipy.signal import find_peaks

    t, fs, envelope, filtered, chewing, spans = _prepare_signal(sensor)
    threshold = (
        sensor["threshold"].to_numpy(dtype=float) if "threshold" in sensor else np.zeros_like(envelope)
    )
    noise = sensor["noise"].to_numpy(dtype=float) if "noise" in sensor else np.zeros_like(envelope)
    distance = max(1, round(0.25 * fs))
    prominence = float(params.get("prominence") or max(1.0, np.std(filtered) * 0.6))
    peaks = np.concatenate(
        [
            start + find_peaks(filtered[start:end], distance=distance, prominence=prominence)[0]
            for start, end in spans
        ]
    )
    peak_t = t[peaks]
    # Motion outside firmware bouts remains visible but cannot set chewing cadence.
    in_chew = chewing.astype(bool)
    chew_peaks = peaks[in_chew[peaks]]
    chew_runs = []
    intervals = []
    for start, end in spans:
        for a, b in _chew_runs(t[start:end], chewing[start:end]):
            chew_runs.append((a, b))
            intervals.extend(np.diff(peak_t[(peak_t >= a) & (peak_t <= b) & in_chew[peaks]]))
    rate_cpm = float(60.0 / np.median(intervals)) if intervals else None

    progress(65.0, "computing window features")
    features = _segment_features(t, envelope, filtered, fs, chewing, spans)
    if should_stop():
        raise RuntimeError("cancelled")

    progress(90.0, "writing outputs")
    out = Path(session.root) / "pipeline"
    out.mkdir(parents=True, exist_ok=True)
    signal_df = pd.DataFrame(
        {
            "t": t,
            "envelope": envelope,
            "filtered": filtered,
            "threshold": threshold,
            "noise": noise,
            "chewing": chewing,
        }
    )
    signal_df.to_csv(out / "signal.csv", index=False)
    chew_df = pd.DataFrame(
        {
            "t": peak_t,
            "amplitude": filtered[peaks] if len(peaks) else [],
            "in_chewing": in_chew[peaks] if len(peaks) else [],
        }
    )
    chew_df.to_csv(out / "chews.csv", index=False)
    features.to_csv(out / "features.csv", index=False)

    x, env_ds = _downsample(t, envelope)
    _, filt_ds = _downsample(t, filtered)
    _, thr_ds = _downsample(t, threshold)
    _, noise_ds = _downsample(t, noise)
    _, chew_ds = _downsample(t, chewing.astype(float))

    summary = {
        "session": session.id,
        "samples": int(len(sensor)),
        "duration_s": round(float(t[-1] - t[0]), 2),
        "sensor_rate_hz": round(fs, 1),
        "peaks_total": int(len(peaks)),
        "chew_peaks": int(len(chew_peaks)),
        "chewing_fraction": round(float(chewing.mean()), 3),
        "chewing_rate_cpm": round(rate_cpm, 1) if rate_cpm is not None else None,
        "chew_intervals": len(intervals),
        "sensor_gaps": len(spans) - 1,
        "chew_runs": len(chew_runs),
        "active_chewing_s": round(sum(end - start for start, end in chew_runs), 2),
        "peak_interval_mean_s": round(float(np.mean(intervals)), 3) if len(intervals) else None,
        "peak_interval_std_s": round(float(np.std(intervals)), 3) if len(intervals) else None,
        "features_rows": int(len(features)),
        "signal_csv": str(out / "signal.csv"),
        "chews_csv": str(out / "chews.csv"),
        "features_csv": str(out / "features.csv"),
    }
    (out / "signal_summary.json").write_text(json.dumps(summary, indent=2))
    progress(100.0, "signal done")
    return {
        "summary": summary,
        "series": {
            "t": x.tolist(),
            "envelope": env_ds.tolist(),
            "filtered": filt_ds.tolist(),
            "threshold": thr_ds.tolist(),
            "noise": noise_ds.tolist(),
            "chewing": chew_ds.tolist(),
        },
        "peaks": [{"t": float(v)} for v in peak_t.tolist()],
        "runs": [{"start": float(a), "end": float(b)} for a, b in chew_runs],
    }


def _chew_runs(t: np.ndarray, chewing: np.ndarray) -> list[tuple[float, float]]:
    runs: list[tuple[float, float]] = []
    start = None
    for i, flag in enumerate(chewing):
        if flag and start is None:
            start = t[i]
        elif not flag and start is not None:
            runs.append((float(start), float(t[i])))
            start = None
    if start is not None:
        runs.append((float(start), float(t[-1])))
    return runs


def _window_features(
    t: np.ndarray, envelope: np.ndarray, filtered: np.ndarray, fs: float, chewing: np.ndarray
) -> pd.DataFrame:
    from scipy.signal import welch

    win = max(8, round(2.0 * fs))
    step = max(1, win // 2)
    rows = []
    for start in range(0, max(1, len(envelope) - win + 1), step):
        end = min(len(envelope), start + win)
        seg_env = envelope[start:end]
        seg_f = filtered[start:end]
        seg_chew = chewing[start:end]
        if len(seg_f) < 8:
            continue
        freqs, power = welch(seg_f, fs=fs, nperseg=min(len(seg_f), max(8, round(fs * 2))))
        band = (freqs >= 1.0) & (freqs <= 4.0)
        total = (
            float(np.trapezoid(power, freqs)) if hasattr(np, "trapezoid") else float(np.trapz(power, freqs))
        )
        band_energy = (
            float(np.trapezoid(power[band], freqs[band]))
            if band.any() and hasattr(np, "trapezoid")
            else (float(np.trapz(power[band], freqs[band])) if band.any() else 0.0)
        )
        rows.append(
            {
                "t": float(t[start]),
                "mean": float(seg_env.mean()),
                "std": float(seg_env.std()),
                "rms": float(np.sqrt(np.mean(seg_f**2))),
                "peak": float(np.max(seg_f)),
                "chewing_fraction": float(seg_chew.mean()),
                "band_ratio": float(band_energy / total) if total > 1e-9 else 0.0,
                "spectral_centroid": float(np.sum(freqs * power) / np.sum(power))
                if np.sum(power) > 1e-9
                else 0.0,
                "kurtosis": float(pd.Series(seg_f).kurt()) if len(seg_f) > 3 else 0.0,
            }
        )
    return pd.DataFrame(rows)


def train_model(session_paths: list[str], model_type: str = "rf", out_path: str | None = None) -> dict:
    """Train a chewing/talking/resting classifier from labeled windows.

    Label files live at `<session>/labels.csv` with columns `start_s,end_s,label`.
    """
    import joblib
    from sklearn.ensemble import RandomForestClassifier
    from sklearn.metrics import classification_report, confusion_matrix
    from sklearn.model_selection import GroupKFold, cross_val_predict
    from sklearn.pipeline import make_pipeline
    from sklearn.preprocessing import StandardScaler
    from sklearn.svm import SVC

    rows = []
    for path in session_paths:
        session = load_session(path)
        if session.sensor.empty:
            continue
        labels_path = Path(path) / "labels.csv"
        if not labels_path.exists():
            continue
        labels = pd.read_csv(labels_path)
        if not {"start_s", "end_s", "label"}.issubset(labels.columns):
            continue
        feats = _window_features_for_session(session)
        if feats.empty:
            continue
        for _, label in labels.iterrows():
            mask = (feats["t"] >= label["start_s"]) & (feats["t"] < label["end_s"])
            sub = feats.loc[mask].copy()
            sub["label"] = label["label"]
            sub["group"] = Path(path).name
            rows.append(sub)
    if not rows:
        raise ValueError("no labeled windows found; add labels.csv files with start_s,end_s,label")
    data = pd.concat(rows, ignore_index=True)
    feature_cols = ["mean", "std", "rms", "peak", "band_ratio", "spectral_centroid", "kurtosis"]
    x = data[feature_cols].fillna(0).to_numpy()
    y = data["label"].astype(str).to_numpy()
    groups = data["group"].to_numpy()
    n_splits = min(5, len(set(groups)))
    if n_splits < 2:
        raise ValueError("need at least two labeled sessions for grouped cross-validation")

    if model_type == "svm":
        model = make_pipeline(StandardScaler(), SVC(kernel="rbf", C=1.0, class_weight="balanced"))
    else:
        model = make_pipeline(
            StandardScaler(),
            RandomForestClassifier(n_estimators=300, class_weight="balanced", random_state=0),
        )
    cv = GroupKFold(n_splits=n_splits)
    pred = cross_val_predict(model, x, y, cv=cv, groups=groups)
    report = classification_report(y, pred, output_dict=True, zero_division=0)
    matrix = confusion_matrix(y, pred, labels=sorted(set(y))).tolist()
    model.fit(x, y)
    out = Path(out_path) if out_path else Path(session_paths[0]) / "pipeline" / f"chew_{model_type}.joblib"
    out.parent.mkdir(parents=True, exist_ok=True)
    joblib.dump({"model": model, "features": feature_cols, "labels": sorted(set(y))}, out)
    return {
        "model": str(out),
        "type": model_type,
        "rows": int(len(data)),
        "classes": sorted(set(y)),
        "accuracy": round(float(report.get("accuracy", 0.0)), 3),
        "report": report,
        "confusion_matrix": matrix,
    }


def _prepare_signal(sensor: pd.DataFrame):
    """Filter contiguous observations separately. Never interpolate across a lost packet."""
    from scipy.signal import butter, filtfilt

    t = relative_seconds(sensor["device_ms"]).to_numpy()
    env = sensor["envelope"].to_numpy(dtype=float)
    if not np.isfinite(t).all() or not np.isfinite(env).all():
        raise ValueError("nonfinite sensor timestamp or envelope")
    dt = np.diff(t)
    step = float(np.median(dt)) if len(dt) else 0.02
    if step <= 0 or step >= 0.125:
        raise ValueError("invalid sampling rate for the 0.5–4 Hz jaw filter")
    fs = 1.0 / step
    gaps = dt > 3 * step + 1e-9
    if "seq" in sensor:
        seq = sensor["seq"].to_numpy(dtype=float)
        if not np.isfinite(seq).all() or (np.diff(seq) <= 0).any():
            raise ValueError("invalid or non-increasing sensor sequence")
        gaps |= np.diff(seq) != 1
    edges = [0, *(np.flatnonzero(gaps) + 1), len(env)]
    spans = list(zip(edges[:-1], edges[1:], strict=True))
    chewing = sensor["chewing"].to_numpy(dtype=int) if "chewing" in sensor else np.zeros(len(env), int)
    if not np.isin(chewing, [0, 1]).all():
        raise ValueError("invalid chewing flag")
    b, a = butter(4, [0.5, 4.0], btype="bandpass", fs=fs)
    filtered = np.empty_like(env)
    for start, end in spans:
        part = env[start:end]
        centered = part - part.mean()
        filtered[start:end] = filtfilt(b, a, centered) if len(part) > 3 * max(len(a), len(b)) else centered
    return t, fs, env, filtered, chewing, spans


def _segment_features(t, env, filtered, fs, chewing, spans):
    blocks = [
        _window_features(t[a:b], env[a:b], filtered[a:b], fs, chewing[a:b]) for a, b in spans if b - a >= 8
    ]
    return pd.concat(blocks, ignore_index=True) if blocks else pd.DataFrame()


def _window_features_for_session(session: SessionData) -> pd.DataFrame:
    if session.sensor.empty:
        return pd.DataFrame()
    t, fs, env, filtered, chewing, spans = _prepare_signal(session.sensor)
    return _segment_features(t, env, filtered, fs, chewing, spans)


def classify_session(path: str | Path, model_path: str | Path) -> dict:
    import joblib

    session = load_session(path)
    feats = _window_features_for_session(session)
    if feats.empty:
        raise ValueError("no feature windows")
    bundle = joblib.load(model_path)
    model = bundle["model"]
    cols = bundle["features"]
    pred = model.predict(feats[cols].fillna(0).to_numpy())
    out = Path(session.root) / "pipeline"
    out.mkdir(parents=True, exist_ok=True)
    result = feats[["t"]].copy()
    result["prediction"] = pred
    result.to_csv(out / "chew_classification.csv", index=False)
    counts = pd.Series(pred).value_counts().to_dict()
    return {
        "csv": str(out / "chew_classification.csv"),
        "counts": {str(k): int(v) for k, v in counts.items()},
    }
