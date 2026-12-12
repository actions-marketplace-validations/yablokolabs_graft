#!/usr/bin/env python3
"""A process host for the intent example. It speaks Graft's JSON-lines
protocol and answers host/llm.classify with a keyword rule instead of a
model, so the example runs offline:

    graft run examples/intent yabloko/classify-intent \
        --input '{"text": "I want my money back"}' \
        --hole 'yabloko/classify-intent#threshold=0.7' \
        --host-cmd 'python3 examples/intent/keyword_host.py'

A real host would call a model here and report the cost in "usd".
"""
import json
import sys

RULES = {"cancel": ["cancel", "stop", "unsubscribe"], "refund": ["refund", "money back"]}

for line in sys.stdin:
    req = json.loads(line)
    if req["fn"] != "host/llm.classify":
        out = {"id": req["id"], "error": "missing"}
    else:
        text = req["args"]["text"].lower()
        label, conf = "other", 0.55
        for name, words in RULES.items():
            if name in req["args"]["labels"] and any(w in text for w in words):
                label, conf = name, 0.9
        out = {"id": req["id"], "ok": {"confidence": conf, "value": label}, "usd": 0.0}
    print(json.dumps(out), flush=True)
