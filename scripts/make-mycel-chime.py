#!/usr/bin/env python3
"""Deterministically render Mycel's original incoming-message cue as PCM WAV."""
from math import exp, pi, sin
from pathlib import Path
from struct import pack
import wave

RATE = 44_100
DURATION = .234
DESTINATION = Path(__file__).resolve().parents[1] / "apps/mycel-app/src-tauri/sounds/mycel-incoming.wav"

def voice(t, start, hz, gain):
    t -= start
    if t <= 0: return 0.
    attack = min(1., t / .014)
    release = exp(-t / .071)
    phase = 2*pi*hz*(t - .026*t*t)
    return gain * (attack*attack) * release * (sin(phase) + .17*sin(phase*2.005))

def sample(t):
    return (voice(t, .003, 612., .17) + voice(t, .074, 809., .135)) * min(1., max(0., (DURATION-t)/.032))

with wave.open(str(DESTINATION), "wb") as f:
    f.setparams((1, 2, RATE, 0, "NONE", "not compressed"))
    f.writeframes(b''.join(pack('<h', round(32767*sample(i/RATE))) for i in range(round(DURATION*RATE))))
