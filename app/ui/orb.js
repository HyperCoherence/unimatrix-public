// The orb: who is talking and what the agent is doing, and nothing else. Its colour and
// motion are the state. Each state has its own shape, and the orb morphs between them:
// a soft blob at rest, a voice-driven edge while the user talks, sparks drawn in while
// a recording is sent, three turning lobes while the agent thinks, steps rising out of
// it while it works, and a ring of bars while it speaks. Drawn after PocketDaemon's orb,
// for a bright surface.

// Blue is the user's: talking, and the next move. The other colours are the agent's.
const ORB_STATES = {
  offline: { color: [161, 161, 166], accent: [199, 199, 204], energy: 0.05, spin: 0.005 },
  ready: { color: [130, 146, 174], accent: [176, 190, 214], energy: 0.18, spin: 0.03 },
  listening: { color: [10, 109, 230], accent: [71, 163, 255], energy: 0.5, spin: 0.08 },
  sending: { color: [10, 109, 230], accent: [124, 77, 255], energy: 0.45, spin: 0.6 },
  thinking: { color: [124, 77, 255], accent: [192, 132, 252], energy: 0.62, spin: 0.42 },
  working: { color: [8, 160, 154], accent: [56, 208, 200], energy: 0.55, spin: 0.25 },
  speaking: { color: [27, 154, 75], accent: [74, 222, 128], energy: 0.55, spin: 0.15 },
  yours: { color: [10, 109, 230], accent: [71, 163, 255], energy: 0.28, spin: 0.04 },
};
const ORB_NAMES = Object.keys(ORB_STATES);
// How often a settled orb draws, in ms, in the states that last. At rest it moves slowly, and at work or
// thinking not much faster, so it looks the same and leaves the GPU alone. A voice or a change draws every frame.
const CALM_FRAME_MS = { offline: 50, ready: 50, yours: 50, working: 33, thinking: 33 };
const TWO_PI = Math.PI * 2;
const WAVE_LIFE = 1.5;
const orbStill = matchMedia("(prefers-reduced-motion: reduce)");

const mixColour = (a, b, t) => a.map((value, index) => value + (b[index] - value) * t);
const rgba = (c, alpha) => `rgba(${c[0] | 0}, ${c[1] | 0}, ${c[2] | 0}, ${Math.max(0, Math.min(1, alpha))})`;
const ease = (dt, rate) => 1 - Math.exp(-dt * rate);

// How long a frame of this screen lasts, in ms, as two of them in a row tell. One the page was late for counts as one at 60 Hz.
const SIXTIETH = 1000 / 60;
let screenFrame = SIXTIETH;

/**
 * How long a loop that draws on a grid of `every` ms can sleep after its frame at `now`: until half a screen frame before
 * the first frame past the next time on the grid. That one draws, and the frames before it, which would not, are never asked for.
 */
function napAfter(now, every) {
  const due = (Math.floor(now / every) + 1) * every;
  return now + Math.ceil((due - now) / screenFrame) * screenFrame - screenFrame / 2 - performance.now();
}

/** Asks for the frames of something that moves, one at a time, each at once or after a sleep. */
class FrameLoop {
  constructor(run) {
    this.timer = 0;
    this.request = 0;
    this.run = (now) => { this.request = 0; run(now); };
  }

  /** The next frame, in `nap` ms if that is long enough to sleep. It takes the place of one asked for before. */
  ask(nap = 0) {
    this.stop();
    const until = performance.now() + nap;
    // In short timers, as one of more than 32 ms may end several ms late and miss its frame.
    const sleep = () => {
      const left = until - performance.now();
      this.timer = left >= 1 ? setTimeout(sleep, Math.min(left, 30)) : 0;
      if (!this.timer) this.request = requestAnimationFrame(this.run);
    };
    sleep();
  }

  /** Ends a sleep: its frame is asked for at once. */
  wake() {
    if (this.timer) this.ask();
  }

  stop() {
    clearTimeout(this.timer);
    cancelAnimationFrame(this.request);
    this.timer = this.request = 0;
  }

  /** Whether a frame is on its way, the loop asleep until then or not. */
  get pending() {
    return this.timer || this.request;
  }
}

class Orb {
  /** `level()` gives the loudness of whoever is talking, from 0 to 1. */
  constructor(canvas, level) {
    this.canvas = canvas;
    this.level = level;
    this.state = "ready";
    const start = ORB_STATES.ready;
    Object.assign(this, { t: 0, colour: start.color, accent: start.accent, energy: start.energy, spinSpeed: start.spin, spin: 0, loud: 0, kickAt: -10, lastRipple: -10 });
    this.weights = Object.fromEntries(ORB_NAMES.map((name) => [name, name === "ready" ? 1 : 0]));
    this.waves = [];
    // How many agents are at work: the dial lights one arc for each.
    this.workers = 0;
    this.lit = 0;
    this.last = 0;
    this.loop = new FrameLoop((now) => this.frame(now));
    // The frame before, while this one was asked for right after it.
    this.before = null;
    this.running = false;
  }

  set(state) {
    if (!ORB_STATES[state] || state === this.state) return;
    this.state = state;
    this.kickAt = this.t;
    this.waves.push({ born: this.t, strength: 1, colour: ORB_STATES[state].color });
    this.loop.wake();
  }

  /** So many agents are at work now. A dial that stands still, with reduced motion, shows it at once. */
  count(workers) {
    if (workers === this.workers) return;
    this.workers = workers;
    this.loop.wake();
  }

  /** Something an agent sent has arrived: a ripple in the agent's green, and a wobble. */
  ping() {
    this.waves.push({ born: this.t, strength: 1, colour: ORB_STATES.speaking.color });
    this.kickAt = this.t;
    this.loop.wake();
  }

  ripple() {
    this.waves.push({ born: this.t, strength: 0.45, colour: ORB_STATES.working.color });
    this.loop.wake();
  }

  start() {
    if (this.running) { this.loop.wake(); return; }
    this.running = true;
    this.last = performance.now();
    this.loop.ask();
  }

  stop() {
    this.running = false;
    this.loop.stop();
  }

  frame(now) {
    if (!this.running) return;
    // A canvas taken off the page ends its orb.
    if (!this.canvas.isConnected) { this.running = false; return; }
    if (this.before !== null && now > this.before) screenFrame += (Math.min(now - this.before, SIXTIETH) - screenFrame) * 0.1;
    // A settled orb sleeps until the next frame it draws. The grid is of the frame's own time, so the light along Home's
    // lines draws on the same frames.
    const calm = this.calm;
    const nap = calm ? napAfter(now, calm) : 0;
    this.before = nap >= 1 ? null : now;
    this.loop.ask(nap);
    if (this.largeHome && orbStill.matches) {
      this.last = now;
      const key = [this.state, this.workers, this.canvas.clientWidth, devicePixelRatio].join("/");
      if (this.stillKey !== key || this.waves.length) {
        this.step(0, true);
        if (this.stillKey !== key) this.draw();
        this.stillKey = key;
      }
      return;
    }
    this.stillKey = null;
    if (calm && Math.floor(now / calm) === Math.floor(this.last / calm)) return;
    const dt = Math.min(0.1, Math.max(0, (now - this.last) / 1000)) * (orbStill.matches ? 0.25 : 1);
    this.last = now;
    this.step(dt);
    this.draw();
  }

  /** The ms between draws: a lasting state's pace once settled, with no ripple, wobble, voice or change of colour under way. */
  get calm() {
    const settled = !this.waves.length && this.t - this.kickAt > 1.2 && this.weights[this.state] > 0.995 && this.loud < 0.01;
    return settled ? CALM_FRAME_MS[this.state] ?? 0 : 0;
  }

  step(dt, still = false) {
    this.t += dt;
    const target = ORB_STATES[this.state];
    if (still) {
      Object.assign(this, { t: 0, spin: 0, loud: 0, kickAt: -10, lastRipple: -10, waves: [],
        colour: target.color, accent: target.accent, energy: target.energy, spinSpeed: target.spin, lit: Math.min(this.workers, 12) });
      for (const name of ORB_NAMES) this.weights[name] = Number(name === this.state);
      return;
    }
    const k = ease(dt, 4.5);
    this.colour = mixColour(this.colour, target.color, k);
    this.accent = mixColour(this.accent, target.accent, k);
    this.energy += (target.energy - this.energy) * k;
    this.spinSpeed += (target.spin - this.spinSpeed) * ease(dt, 2.5);
    this.spin = (this.spin + this.spinSpeed * dt) % 1;
    for (const name of ORB_NAMES) this.weights[name] += ((name === this.state ? 1 : 0) - this.weights[name]) * k;
    this.lit += (Math.min(this.workers, 12) - this.lit) * ease(dt, 3);
    const heard = this.state === "listening" || this.state === "speaking" ? Math.min(1, this.level() || 0) : 0;
    // Fast attack, slower release, like a level meter.
    this.loud += (heard - this.loud) * ease(dt, heard > this.loud ? 16 : 5);
    if (this.state === "listening" && this.loud > 0.3 && this.t - this.lastRipple > 0.3) {
      this.waves.push({ born: this.t, strength: this.loud * 0.6, colour: this.colour });
      this.lastRipple = this.t;
    }
    this.waves = this.waves.filter((wave) => this.t - wave.born < WAVE_LIFE);
  }

  /** A damped wobble after each change of state: squash, overshoot, settle. */
  get kick() {
    const since = this.t - this.kickAt;
    return since > 1.2 ? 0 : Math.sin(since * 14) * Math.exp(-since * 5);
  }

  draw() {
    const canvas = this.canvas;
    const ratio = devicePixelRatio || 1;
    const size = canvas.clientWidth;
    if (!size) return;
    if (canvas.width !== Math.round(size * ratio)) { canvas.width = Math.round(size * ratio); canvas.height = Math.round(size * ratio); }
    const ctx = canvas.getContext("2d");
    ctx.setTransform(ratio, 0, 0, ratio, 0, 0);
    ctx.clearRect(0, 0, size, size);
    const c = size / 2;
    const maxR = size / 2;
    const dim = this.weights.offline;
    const colour = mixColour(this.colour, [142, 142, 147], dim * 0.6);
    const accent = mixColour(this.accent, [174, 174, 178], dim * 0.6);
    const e = this.energy;
    const kick = this.kick;
    const coreR = maxR * 0.4 * (1 + 0.07 * this.loud + 0.02 * Math.sin(this.t * 1.7) + 0.06 * kick);
    this.aura(ctx, c, coreR, maxR, colour, e);
    this.wavesLayer(ctx, c, maxR, coreR);
    this.ticks(ctx, c, maxR, colour, accent, e);
    this.ring(ctx, c, maxR, colour, accent, e);
    if (this.weights.sending > 0.01) this.sparks(ctx, c, maxR, coreR, colour);
    if (this.weights.thinking > 0.01) this.orbiters(ctx, c, maxR, colour, accent);
    if (this.weights.speaking > 0.01) this.equalizer(ctx, c, coreR, colour, accent);
    this.core(ctx, c, coreR, colour, accent, e, kick);
  }

  aura(ctx, c, coreR, maxR, colour, e) {
    const r = Math.min(maxR, coreR * (2 + 0.5 * e + 0.6 * this.loud));
    const alpha = 0.1 + 0.22 * e + 0.2 * this.loud;
    const gradient = ctx.createRadialGradient(c, c, coreR * 0.4, c, c, r);
    gradient.addColorStop(0, rgba(colour, alpha));
    gradient.addColorStop(0.5, rgba(colour, alpha * 0.3));
    gradient.addColorStop(1, rgba(colour, 0));
    ctx.fillStyle = gradient;
    ctx.beginPath();
    ctx.arc(c, c, r, 0, TWO_PI);
    ctx.fill();
  }

  wavesLayer(ctx, c, maxR, coreR) {
    for (const wave of this.waves) {
      const p = Math.min(1, (this.t - wave.born) / WAVE_LIFE);
      const eased = 1 - (1 - p) ** 3;
      ctx.strokeStyle = rgba(wave.colour, (1 - p) * 0.5 * wave.strength);
      ctx.lineWidth = 0.8 + 3 * (1 - p) * wave.strength;
      ctx.beginPath();
      ctx.arc(c, c, coreR + (maxR * 0.98 - coreR) * eased, 0, TWO_PI);
      ctx.stroke();
    }
  }

  /** A faint ring of ticks turning slowly, with one marker sweeping it. */
  ticks(ctx, c, maxR, colour, accent, e) {
    const r = maxR * 0.9;
    const turn = -this.spin * TWO_PI * 0.35;
    ctx.lineCap = "round";
    for (let i = 0; i < 72; i++) {
      const a = turn + (i * TWO_PI) / 72;
      const major = i % 6 === 0;
      const length = major ? maxR * 0.045 : maxR * 0.018;
      ctx.strokeStyle = rgba(colour, 0.08 + 0.16 * e);
      ctx.lineWidth = major ? 1.5 : 1;
      ctx.beginPath();
      ctx.moveTo(c + Math.cos(a) * r, c + Math.sin(a) * r);
      ctx.lineTo(c + Math.cos(a) * (r - length), c + Math.sin(a) * (r - length));
      ctx.stroke();
    }
    const m = this.spin * TWO_PI * 1.5;
    ctx.fillStyle = rgba(accent, 0.3 + 0.5 * e);
    ctx.beginPath();
    ctx.arc(c + Math.cos(m) * r, c + Math.sin(m) * r, 2.6, 0, TWO_PI);
    ctx.fill();
    this.arcs(ctx, c, r - maxR * 0.022, turn);
  }

  /** One teal arc on the dial for each agent at work, spread from the top and turning with the ticks. */
  arcs(ctx, c, r, turn) {
    if (this.lit < 0.02) return;
    const slot = TWO_PI / 12;
    const glow = ORB_STATES.working.color;
    ctx.lineCap = "round";
    ctx.lineWidth = Math.max(2, r * 0.05);
    for (let i = 0; i < Math.ceil(this.lit); i++) {
      const shown = Math.min(1, this.lit - i);
      const middle = -Math.PI / 2 + turn + (i % 2 ? 1 : -1) * Math.ceil(i / 2) * slot;
      const half = slot * 0.32 * shown;
      ctx.strokeStyle = rgba(glow, 0.9 * shown);
      ctx.beginPath();
      ctx.arc(c, c, r, middle - half, middle + half);
      ctx.stroke();
    }
  }

  /** A ring that sweeps from the state's colour to its accent, turning with the state's speed. */
  ring(ctx, c, maxR, colour, accent, e) {
    const r = maxR * 0.68;
    const width = 1.2 + 1.8 * e + 3 * this.loud;
    let stroke = rgba(colour, 0.5);
    if (ctx.createConicGradient) {
      const sweep = ctx.createConicGradient(this.spin * TWO_PI, c, c);
      sweep.addColorStop(0, rgba(colour, 0));
      sweep.addColorStop(0.35, rgba(colour, 0.85));
      sweep.addColorStop(0.6, rgba(accent, 0.75));
      sweep.addColorStop(0.85, rgba(accent, 0));
      sweep.addColorStop(1, rgba(colour, 0));
      stroke = sweep;
    }
    ctx.strokeStyle = stroke;
    ctx.lineWidth = width;
    ctx.beginPath();
    ctx.arc(c, c, r, 0, TWO_PI);
    ctx.stroke();
    ctx.strokeStyle = rgba(colour, 0.1 + 0.08 * e);
    ctx.lineWidth = 1;
    ctx.beginPath();
    ctx.arc(c, c, r, 0, TWO_PI);
    ctx.stroke();
  }

  /** Sending: sparks spiral in from the rim and are taken in by the core. */
  sparks(ctx, c, maxR, coreR, colour) {
    const w = this.weights.sending;
    for (let i = 0; i < 14; i++) {
      const phase = (this.t * 0.9 + i / 14) % 1;
      const r = maxR * 0.94 - (maxR * 0.94 - coreR * 0.8) * phase * phase;
      const a = (i * TWO_PI) / 14 + phase * 2.2;
      const alpha = Math.sin(phase * Math.PI) * w;
      ctx.fillStyle = rgba(colour, 0.85 * alpha);
      ctx.beginPath();
      ctx.arc(c + Math.cos(a) * r, c + Math.sin(a) * r, 2.2 * (1 - phase * 0.5), 0, TWO_PI);
      ctx.fill();
    }
  }

  /** Thinking: dots orbit the core in both directions. */
  orbiters(ctx, c, maxR, colour, accent) {
    const w = this.weights.thinking;
    for (let i = 0; i < 6; i++) {
      const a = this.t * (0.9 + i * 0.17) * (i % 2 ? -1 : 1) + i * (TWO_PI / 6);
      const r = maxR * (0.74 + 0.1 * Math.sin(this.t * 1.3 + i));
      const dot = 1.6 + 1.4 * ((Math.sin(this.t * 2.2 + i * 1.7) + 1) / 2);
      const tint = i % 2 ? accent : colour;
      ctx.fillStyle = rgba(tint, 0.18 * w);
      ctx.beginPath();
      ctx.arc(c + Math.cos(a) * r, c + Math.sin(a) * r, dot * 3, 0, TWO_PI);
      ctx.fill();
      ctx.fillStyle = rgba(tint, 0.9 * w);
      ctx.beginPath();
      ctx.arc(c + Math.cos(a) * r, c + Math.sin(a) * r, dot, 0, TWO_PI);
      ctx.fill();
    }
  }

  /** Speaking: bars bloom around the core with the agent's voice. */
  equalizer(ctx, c, coreR, colour, accent) {
    const w = this.weights.speaking;
    const base = coreR * 1.16;
    ctx.lineCap = "round";
    ctx.lineWidth = 2.4;
    for (let i = 0; i < 56; i++) {
      const a = (i * TWO_PI) / 56 - Math.PI / 2;
      const n = (Math.sin(i * 0.9 + this.t * 7) * 0.5 + Math.sin(i * 0.37 - this.t * 4.3) * 0.35 + Math.sin(i * 2.1 + this.t * 11) * 0.15 + 1) / 2;
      const length = coreR * (0.04 + (0.1 + 0.55 * this.loud) * n) * w;
      ctx.strokeStyle = rgba(mixColour(colour, accent, n), 0.85 * w);
      ctx.beginPath();
      ctx.moveTo(c + Math.cos(a) * base, c + Math.sin(a) * base);
      ctx.lineTo(c + Math.cos(a) * (base + length), c + Math.sin(a) * (base + length));
      ctx.stroke();
    }
  }

  /** The core's edge at angle `a`: every state's shape, blended by how much of it is showing. */
  radius(a, r) {
    const t = this.t;
    const w = this.weights;
    const blob = Math.sin(a * 3 + t * 1.3) * 0.5 + Math.sin(a * 5 - t * 1.7) * 0.3 + Math.sin(a * 8 + t * 0.9) * 0.2;
    const turn = this.spin * TWO_PI;
    let f = 0;
    f += w.offline * (0.9 + 0.02 * blob);
    f += w.ready * (1 + 0.05 * blob);
    f += w.yours * (1 + 0.04 * blob);
    f += w.sending * (0.64 + 0.035 * Math.sin(a * 6 + t * 9));
    const spikes = Math.sin(a * 9 + t * 6) * 0.5 + Math.sin(a * 14 - t * 9) * 0.3 + Math.sin(a * 5 + t * 3) * 0.2;
    f += w.listening * (1 + (0.03 + 0.22 * this.loud) * spikes + 0.03 * blob);
    const lobe = Math.max(0, Math.cos(3 * (a - turn)));
    f += w.thinking * (0.8 + 0.28 * lobe ** 1.6 + 0.02 * blob);
    const facets = Math.max(0, Math.cos(6 * (a + turn)));
    f += w.working * (0.92 + 0.06 * facets ** 2 + 0.03 * blob);
    f += w.speaking * (0.96 + (0.03 + 0.1 * this.loud) * Math.sin(a * 4 - t * 5) + 0.03 * blob);
    return r * f;
  }

  core(ctx, c, r, colour, accent, e, kick) {
    const sx = 1 + 0.08 * kick;
    const sy = 1 - 0.08 * kick;
    const path = new Path2D();
    for (let i = 0; i <= 144; i++) {
      const a = (i * TWO_PI) / 144;
      const rr = this.radius(a, r);
      const x = c + Math.cos(a) * rr * sx;
      const y = c + Math.sin(a) * rr * sy;
      if (i === 0) path.moveTo(x, y); else path.lineTo(x, y);
    }
    path.closePath();
    // A soft glow under the core: it floats over the page.
    ctx.save();
    ctx.shadowColor = rgba(colour, 0.35 + 0.3 * this.loud);
    ctx.shadowBlur = 18 + 18 * this.loud;
    const body = ctx.createRadialGradient(c - r * 0.3, c - r * 0.4, r * 0.05, c, c, r * 1.25);
    body.addColorStop(0, rgba(mixColour(colour, [255, 255, 255], 0.6), 1));
    body.addColorStop(0.4, rgba(colour, 1));
    body.addColorStop(1, rgba(mixColour(accent, [20, 24, 40], 0.3), 1));
    ctx.fillStyle = body;
    ctx.fill(path);
    ctx.restore();
    // A swirl of the accent drifting inside.
    ctx.save();
    ctx.clip(path);
    const phase = this.t * (1.2 + 2.5 * e);
    const sx2 = c + Math.cos(phase * 0.6) * r * 0.3;
    const sy2 = c + Math.sin(phase * 0.6) * r * 0.3;
    const swirl = ctx.createRadialGradient(sx2, sy2, 0, sx2, sy2, r * 0.7);
    swirl.addColorStop(0, rgba(accent, 0.5));
    swirl.addColorStop(1, rgba(accent, 0));
    ctx.fillStyle = swirl;
    ctx.fillRect(c - r * 1.4, c - r * 1.4, r * 2.8, r * 2.8);
    // The glass highlight.
    const hx = c - r * 0.28;
    const hy = c - r * 0.42;
    const highlight = ctx.createRadialGradient(hx, hy, 0, hx, hy, r * 0.5);
    highlight.addColorStop(0, "rgba(255, 255, 255, 0.45)");
    highlight.addColorStop(1, "rgba(255, 255, 255, 0)");
    ctx.fillStyle = highlight;
    ctx.beginPath();
    ctx.ellipse(hx, hy, r * 0.48, r * 0.24, -0.2, 0, TWO_PI);
    ctx.fill();
    ctx.restore();
    ctx.strokeStyle = `rgba(255, 255, 255, ${0.25 + 0.15 * e})`;
    ctx.lineWidth = 1;
    ctx.stroke(path);
  }
}
