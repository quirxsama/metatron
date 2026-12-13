"""Summarize one paired observation. Never estimate missing token counts."""
import argparse
import hashlib
import json
from pathlib import Path

FIELDS = ("input", "output", "reasoning", "cache_read", "cache_write")
MODEL = "opencode-go/deepseek-v4.1-flash"


def read(path):
    return json.loads(path.read_text(encoding="utf8"))


def tokens(turns):
    counts = {}
    for key in FIELDS:
        values = [(t.get("tokens") or {}).get(key) for t in turns]
        counts[key] = sum(values) if values and all(type(v) is int and v >= 0 for v in values) else None
    return counts


def summarize(root):
    data = read(root / "metrics.json")
    turns = list(data["turns"].values())
    if not turns or turns[0]["role"] != "lead":
        raise ValueError("Missing lead")
    if any(t.get("model") not in (MODEL, None) for t in turns):
        raise ValueError("Different resolved model")
    reviews = [t for t in turns if t["role"] == "review"]
    build = [t for t in turns if t["role"] != "review"]
    retries = [t for t in reviews if t.get("retry")]
    product = root / "product"
    sizes = {name: (product / name).stat().st_size for name in ("index.html", "style.css", "app.js")
             if (product / name).is_file()}
    delivered = (root / "delivery.json").exists()
    if delivered and (len(sizes) != 3 or len(turns) != 8 + len(retries) or
                      len(reviews) != 4 + len(retries) or
                      sorted(t["role"] for t in build) != ["app.js", "index.html", "lead", "style.css"] or
                      any(t.get("model") != MODEL for t in turns)):
        raise ValueError("Partial evidence for a claimed delivery")
    workers = [t for t in turns if t["role"] not in ("lead", "review")]
    overlap = None
    if len(workers) == 3 and all("end_s" in t for t in workers):
        overlap = max(0, min(t["end_s"] for t in workers) - max(t["start_s"] for t in workers))
    return dict(delivered=delivered, elapsed_s=data["elapsed_s"], artifacts_s=data.get("artifacts_s"),
                requests=len(turns), resolved_matches=sum(t.get("model") == MODEL for t in turns),
                lead_prompt_sha256=turns[0]["prompt_sha256"], tokens=tokens(turns),
                build_tokens=tokens(build) if len(build) == 4 else None,
                review_tokens=tokens(reviews), review_retries=len(retries),
                prompt_bytes=sum(t["prompt_bytes"] for t in turns), sizes=sizes,
                worker_request_overlap_s=overlap, served_model=None, cost=None,
                turns=[{key: t.get(key) for key in ("role", "target", "retry", "invalid_verdict",
                                                    "start_s", "end_s", "tokens")}
                       for t in turns])


def compare(control, community):
    request = (control / "request.json").read_bytes()
    if request != (community / "request.json").read_bytes():
        raise ValueError("Unmatched project inputs")
    a, b = summarize(control), summarize(community)
    if a["lead_prompt_sha256"] != b["lead_prompt_sha256"]:
        raise ValueError("Unmatched lead prompts")
    matched = a["delivered"] and b["delivered"]
    delta = {}
    if matched:
        for key in ("elapsed_s", "artifacts_s", "prompt_bytes", *FIELDS):
            old, new = (arm["tokens"][key] if key in FIELDS else arm.get(key) for arm in (a, b))
            delta[key] = (new / old - 1) * 100 if old and new is not None else None
    return dict(request_sha256=hashlib.sha256(request).hexdigest(), control=a, community=b,
                paired_delivery=matched, community_change_percent=delta, pairs=1)


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("control", type=Path)
    parser.add_argument("community", type=Path)
    args = parser.parse_args()
    print(json.dumps(compare(args.control, args.community), indent=2))
