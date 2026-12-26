// The piano roll’s drawing: grid, keys, ruler and velocities.
// A part of <signal-piano-roll>’s class (ui/controls/piano-roll.js `withParts`): `this` is the piano roll.

import { beatToX, clamp, contentHeight, gridLines, isBlack, keyName, keyToY, MAX_KEY, xToBeat, yToKey } from '../../lib/piano-roll-model.js';
import { BLACK_SHARE } from '../../lib/audition.js';

const FONT = '-apple-system, BlinkMacSystemFont, "Helvetica Neue", sans-serif';

/** A rounded rectangle path (radius a number or [tl, tr, br, bl]). */
function roundRect(ctx, x, y, w, h, r) {
  ctx.beginPath();
  if (ctx.roundRect) {
    ctx.roundRect(x, y, w, h, r);
    return;
  }
  ctx.rect(x, y, w, h);
}

export class DrawPart {
  /**
   * A canvas's 2D context sized to its box at the device's pixel ratio, times
   * the scale it is seen at (a zoomed plane's transform), so a zoomed roll
   * stays sharp; at most 4 device pixels per CSS pixel each way.
   */
  context(canvas) {
    const w = canvas.clientWidth;
    const h = canvas.clientHeight;
    // The scale it is seen at is measured only when a zoom rests or the roll resizes (\`measureSeen\`), never per frame:
    // a layout read in every playhead frame stalls the whole page.
    let dpr = Math.min(3, Math.max(1, (globalThis.devicePixelRatio || 1) * (this.seenScale ?? 1)));
    // At most about 8 million pixels per canvas, however far it is zoomed.
    const most = 8e6;
    if (w * h * dpr * dpr > most) dpr = Math.max(1, Math.sqrt(most / Math.max(1, w * h)));
    if (canvas.width !== Math.round(w * dpr) || canvas.height !== Math.round(h * dpr)) {
      canvas.width = Math.round(w * dpr);
      canvas.height = Math.round(h * dpr);
    }
    const ctx = canvas.getContext('2d');
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    return { ctx, w, h };
  }

  draw() {
    this.updateToolbar();
    if (!this.canvases || this.view.width === 0) return;
    this.drawGrid();
    this.drawKeys();
    this.drawRuler();
    if (!this.hasAttribute('no-velocity')) this.drawVelocity();
    this.placeScrollbars();
  }

  /** The playhead's beat inside the loop, or null. */
  playhead() {
    if (this.positionBeats === null) return null;
    const L = this.model.length;
    return ((this.positionBeats % L) + L) % L;
  }

  noteFill(velocity, selected, alpha = 1) {
    if (selected) return `rgba(255, 207, 107, ${alpha})`;
    const hue = Number(this.colors['--signal-roll-note-hue']) || 196;
    // Low velocities: darker and greyer; high: bright and saturated.
    const s = 25 + 65 * velocity;
    const l = 26 + 36 * velocity;
    return `hsla(${hue - 18 * velocity}, ${s}%, ${l}%, ${alpha})`;
  }

  drawGrid() {
    const { ctx, w, h } = this.context(this.canvases.grid);
    const v = this.view;
    const c = this.colors;
    ctx.fillStyle = c['--signal-roll-bg'];
    ctx.fillRect(0, 0, w, h);
    // Rows: black-key rows darker, a line under every row, a stronger one under each C.
    const top = clamp(yToKey(0, v), 0, MAX_KEY);
    const bottom = clamp(yToKey(h, v), 0, MAX_KEY);
    for (let k = top; k >= bottom; k--) {
      const y = keyToY(k, v);
      ctx.fillStyle = isBlack(k) ? c['--signal-roll-row-black'] : c['--signal-roll-row'];
      ctx.fillRect(0, y, w, v.rowPx);
      ctx.fillStyle = k % 12 === 0 ? c['--signal-roll-octave'] : c['--signal-roll-line'];
      ctx.fillRect(0, Math.round(y + v.rowPx) - 1, w, 1);
    }
    // Vertical lines: bars, beats, snap subdivisions.
    const b0 = xToBeat(0, v);
    const b1 = xToBeat(w, v);
    const colours = [c['--signal-roll-bar'], c['--signal-roll-beat'], c['--signal-roll-sub']];
    for (const line of gridLines(b0, b1, v, { beatsPerBar: this.beatsPerBar, grid: this.grid })) {
      ctx.fillStyle = colours[line.level];
      ctx.fillRect(Math.round(beatToX(line.beat, v)), 0, 1, h);
    }
    // Outside the loop: shaded.
    const loopX = beatToX(this.model.length, v);
    if (loopX < w) {
      ctx.fillStyle = c['--signal-roll-outside'];
      ctx.fillRect(Math.max(0, loopX), 0, w - Math.max(0, loopX), h);
      ctx.fillStyle = c['--signal-roll-loop'];
      ctx.globalAlpha = 0.7;
      ctx.fillRect(Math.round(loopX) - 1, 0, 2, h);
      ctx.globalAlpha = 1;
    }
    // Notes.
    const selected = this.model.selected;
    const r = Math.min(3, v.rowPx / 4);
    ctx.font = `${Math.min(10, v.rowPx - 3)}px ${FONT}`;
    ctx.textBaseline = 'middle';
    const L = this.model.length;
    for (const n of this.model.notes) {
      if (n.key > top || n.key < bottom || n.start > b1 || n.start + n.length < b0) continue;
      const x = beatToX(n.start, v);
      const y = keyToY(n.key, v);
      const nw = Math.max(2, n.length * v.beatPx - 1);
      const nh = v.rowPx - 1;
      const isSel = selected.has(n.id);
      const outside = n.start >= L;
      ctx.fillStyle = this.noteFill(n.velocity, isSel, outside ? 0.35 : 1);
      roundRect(ctx, x + 0.5, y + 0.5, nw, nh - 0.5, r);
      ctx.fill();
      ctx.lineWidth = 1;
      ctx.strokeStyle = isSel ? '#fff4d6' : 'rgba(0, 0, 0, 0.55)';
      ctx.stroke();
      // A highlight along the top edge.
      if (nh >= 8 && nw > 4) {
        ctx.fillStyle = 'rgba(255, 255, 255, 0.18)';
        ctx.fillRect(x + 2, y + 1.5, nw - 3, 1);
      }
      if (nw > 26 && v.rowPx >= 11) {
        ctx.fillStyle = isSel ? '#3a2a00' : 'rgba(5, 15, 25, 0.8)';
        ctx.fillText(keyName(n.key), x + 4, y + v.rowPx / 2 + 0.5, nw - 6);
      }
    }
    // The rubber band.
    const g = this.gesture;
    if (g?.kind === 'band') {
      const x0 = beatToX(Math.min(g.b0, g.b1), v);
      const x1 = beatToX(Math.max(g.b0, g.b1), v);
      const y0 = keyToY(Math.max(g.k0, g.k1), v);
      const y1 = keyToY(Math.min(g.k0, g.k1), v) + v.rowPx;
      ctx.fillStyle = 'rgba(90, 169, 255, 0.12)';
      ctx.fillRect(x0, y0, x1 - x0, y1 - y0);
      ctx.strokeStyle = 'rgba(90, 169, 255, 0.8)';
      ctx.setLineDash([4, 3]);
      ctx.strokeRect(x0 + 0.5, y0 + 0.5, x1 - x0, y1 - y0);
      ctx.setLineDash([]);
    }
    // The playhead.
    const p = this.playhead();
    if (p !== null) {
      const x = Math.round(beatToX(p, v));
      ctx.fillStyle = c['--signal-roll-playhead'];
      ctx.fillRect(x, 0, 1.5, h);
    }
  }

  drawKeys() {
    const { ctx, w, h } = this.context(this.canvases.keys);
    const v = this.view;
    ctx.fillStyle = '#e9e8e3';
    ctx.fillRect(0, 0, w, h);
    const top = Math.min(MAX_KEY, yToKey(0, v) + 1);
    const bottom = Math.max(0, yToKey(h, v) - 1);
    const p = this.playhead();
    const sounding = new Set();
    if (p !== null) for (const n of this.model.notes) if (p >= n.start && p < n.start + n.length) sounding.add(n.key);
    // The key held down (ADR 0039) is lit as a sounding one, more strongly.
    const pressed = this.pressed?.key;
    const blackW = Math.round(w * BLACK_SHARE);
    // White keys: a boundary where two white keys meet (B|C, E|F) or in the middle of a black key.
    ctx.fillStyle = '#b9b8b2';
    for (let k = top; k >= bottom; k--) {
      const y = keyToY(k, v);
      if ((sounding.has(k) || k === pressed) && !isBlack(k)) {
        const below = isBlack(k - 1) ? v.rowPx / 2 : 0;
        const above = isBlack(k + 1) ? v.rowPx / 2 : 0;
        ctx.fillStyle = k === pressed ? 'rgba(255, 183, 77, 0.85)' : 'rgba(79, 195, 247, 0.55)';
        ctx.fillRect(0, y - above, w, v.rowPx + above + below);
        ctx.fillStyle = '#b9b8b2';
      }
      const pc = k % 12;
      if (pc === 0 || pc === 5) ctx.fillRect(0, Math.round(y + v.rowPx) - 1, w, 1);
      if (isBlack(k)) ctx.fillRect(blackW, Math.round(y + v.rowPx / 2), w - blackW, 1);
    }
    // Black keys with a little depth.
    for (let k = top; k >= bottom; k--) {
      if (!isBlack(k)) continue;
      const y = keyToY(k, v);
      const grad = ctx.createLinearGradient(0, 0, blackW, 0);
      const lit = k === pressed ? ['#a8661a', '#ffb74d', '#e0962e'] : sounding.has(k) ? ['#2d7fa6', '#4fc3f7', '#3aa0cf'] : ['#16171a', '#2c2e33', '#1d1f23'];
      grad.addColorStop(0, lit[0]);
      grad.addColorStop(0.85, lit[1]);
      grad.addColorStop(1, lit[2]);
      ctx.fillStyle = grad;
      roundRect(ctx, 0, y + 0.5, blackW, v.rowPx - 1, [0, 2, 2, 0]);
      ctx.fill();
    }
    // C labels.
    ctx.font = `${Math.min(10, Math.max(8, v.rowPx - 3))}px ${FONT}`;
    ctx.textBaseline = 'middle';
    ctx.textAlign = 'right';
    for (let k = top; k >= bottom; k--) {
      if (k % 12 !== 0) continue;
      const y = keyToY(k, v);
      ctx.fillStyle = k === 60 ? '#1f6f96' : '#6d6c66';
      ctx.fillText(keyName(k), w - 4, y + v.rowPx / 2 + 0.5);
    }
    ctx.textAlign = 'left';
    ctx.fillStyle = '#111317';
    ctx.fillRect(w - 1, 0, 1, h);
  }

  drawRuler() {
    const { ctx, w, h } = this.context(this.canvases.ruler);
    const v = this.view;
    const c = this.colors;
    const grad = ctx.createLinearGradient(0, 0, 0, h);
    grad.addColorStop(0, '#2a2e36');
    grad.addColorStop(1, '#22262d');
    ctx.fillStyle = grad;
    ctx.fillRect(0, 0, w, h);
    // The loop: a strip from 0 to its end, with a handle.
    const loopX = beatToX(this.model.length, v);
    const startX = beatToX(0, v);
    ctx.fillStyle = 'rgba(79, 195, 247, 0.22)';
    ctx.fillRect(startX, 0, loopX - startX, 6);
    ctx.fillStyle = c['--signal-roll-loop'];
    ctx.beginPath();
    ctx.moveTo(loopX, 0);
    ctx.lineTo(loopX, 12);
    ctx.lineTo(loopX - 7, 0);
    ctx.closePath();
    ctx.fill();
    // Bars and beats.
    const bpb = this.beatsPerBar;
    ctx.font = `10px ${FONT}`;
    ctx.textBaseline = 'alphabetic';
    const lines = gridLines(xToBeat(0, v), xToBeat(w, v), v, { beatsPerBar: bpb, grid: 1, minPx: 10 });
    const barPx = bpb * v.beatPx;
    const labelEvery = barPx >= 28 ? 1 : 2 ** Math.ceil(Math.log2(28 / barPx));
    for (const line of lines) {
      const x = Math.round(beatToX(line.beat, v));
      if (line.level === 0) {
        ctx.fillStyle = '#7d8696';
        ctx.fillRect(x, 8, 1, h - 8);
        const bar = Math.round(line.beat / bpb);
        if (bar % labelEvery === 0) {
          ctx.fillStyle = '#c9ced8';
          ctx.fillText(String(bar + 1), x + 4, h - 7);
        }
      } else {
        ctx.fillStyle = '#4c5361';
        ctx.fillRect(x, h - 6, 1, 6);
        if (v.beatPx >= 44) {
          ctx.fillStyle = '#6c7484';
          ctx.fillText(`${Math.floor(line.beat / bpb) + 1}.${(Math.round(line.beat) % bpb) + 1}`, x + 3, h - 7);
        }
      }
    }
    const p = this.playhead();
    if (p !== null) {
      const x = beatToX(p, v);
      ctx.fillStyle = c['--signal-roll-playhead'];
      ctx.beginPath();
      ctx.moveTo(x - 5, h - 9);
      ctx.lineTo(x + 5, h - 9);
      ctx.lineTo(x, h);
      ctx.closePath();
      ctx.fill();
    }
    ctx.fillStyle = '#111317';
    ctx.fillRect(0, h - 1, w, 1);
  }

  drawVelocity() {
    const { ctx, w, h } = this.context(this.canvases.velocity);
    const v = this.view;
    ctx.fillStyle = '#1a1d22';
    ctx.fillRect(0, 0, w, h);
    const pad = 4;
    const span = h - 2 * pad;
    ctx.fillStyle = '#252930';
    for (const f of [0.25, 0.5, 0.75]) ctx.fillRect(0, Math.round(pad + (1 - f) * span), w, 1);
    for (const line of gridLines(xToBeat(0, v), xToBeat(w, v), v, { beatsPerBar: this.beatsPerBar, grid: 1 })) {
      if (line.level > 0) continue;
      ctx.fillStyle = '#2c313a';
      ctx.fillRect(Math.round(beatToX(line.beat, v)), 0, 1, h);
    }
    const b0 = xToBeat(-10, v);
    const b1 = xToBeat(w + 10, v);
    const selected = this.model.selected;
    // Unselected first, so the selected bars are on top.
    for (const pass of [false, true]) {
      for (const n of this.model.notes) {
        if (selected.has(n.id) !== pass || n.start < b0 || n.start > b1) continue;
        const x = Math.round(beatToX(n.start, v)) + 0.5;
        const y = pad + (1 - n.velocity) * span;
        const colour = this.noteFill(n.velocity, pass, 1);
        const barW = clamp(n.length * v.beatPx - 2, 2, 10);
        ctx.fillStyle = colour;
        ctx.globalAlpha = 0.35;
        ctx.fillRect(x - 0.5, y, barW, h - pad - y);
        ctx.globalAlpha = 1;
        ctx.fillRect(x - 0.5, y, 2, h - pad - y);
        ctx.beginPath();
        ctx.arc(x + 0.5, y, 3, 0, Math.PI * 2);
        ctx.fill();
        ctx.strokeStyle = pass ? '#fff4d6' : 'rgba(0,0,0,0.6)';
        ctx.stroke();
      }
    }
  }

  placeScrollbars() {
    const v = this.view;
    const hbar = this.$('.hbar');
    const vbar = this.$('.vbar');
    const total = this.totalBeats() * v.beatPx;
    const hFrac = Math.min(1, v.width / total);
    hbar.hidden = hFrac >= 1;
    hbar.style.width = `${Math.max(24, hFrac * (v.width - 12))}px`;
    hbar.style.left = `${(v.scrollX / total) * (v.width - 12)}px`;
    const content = contentHeight(v);
    const vFrac = Math.min(1, v.height / content);
    vbar.hidden = vFrac >= 1;
    vbar.style.height = `${Math.max(24, vFrac * (v.height - 12))}px`;
    vbar.style.top = `${(v.scrollY / content) * (v.height - 12)}px`;
  }
}
