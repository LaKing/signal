// The layouts’ sizes, and the names of a frame’s own nodes.

/** Geometry, in the layout's own units. */
export const HEADER = 34;

export const ROW = 16;

export const PAD = 8;

export const CHAR = 6.5;

export const MIN_WIDTH = 96;

export const GAP_X = 72;

export const GAP_Y = 24;

export const SWEEPS = 4;

/** Feedback lanes run this far apart, the first GAP_Y / 2 below the lowest box. */
export const LANE = 6;

/** Where an export pseudo-node's pins go: a composite's frame. */
export const INPUTS = '@inputs';

export const OUTPUTS = '@outputs';

/** A chip's top pins (its parameters, ADR 0047 §7) are this far apart… */
export const TOP_PITCH = 12;

/** …and the first this far in from its left edge. */
export const TOP_PAD = 16;
