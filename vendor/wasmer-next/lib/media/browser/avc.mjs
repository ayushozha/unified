import { Status } from "../js/abi.gen.mjs";

function check(value) {
  if (!value) throw Object.assign(new Error("Invalid AVC parameter set or access unit"), { status: Status.InvalidArgument });
}

const extendedProfiles = new Set([44, 83, 86, 100, 110, 118, 122, 128, 134, 135, 138, 139, 144, 244]);

class Bits {
  constructor(nal) {
    check(nal.length > 4 && nal.length <= 4096 && (nal[0] & 0x1f) === 7 && (nal[0] & 0x60));
    const bytes = new Uint8Array(nal.length - 1);
    let length = 0;
    let zeros = 0;
    for (let i = 1; i < nal.length; i++) {
      const byte = nal[i];
      if (zeros >= 2 && byte === 3) {
        check(i + 1 < nal.length && nal[i + 1] <= 3);
        zeros = 0;
        continue;
      }
      bytes[length++] = byte;
      zeros = byte === 0 ? zeros + 1 : 0;
    }
    this.bytes = bytes.subarray(0, length);
    this.offset = 0;
  }

  read(count) {
    check(this.offset + count <= this.bytes.length * 8);
    let value = 0;
    for (let i = 0; i < count; i++) {
      const offset = this.offset++;
      value = value * 2 + ((this.bytes[offset >> 3] >> (7 - (offset & 7))) & 1);
    }
    return value;
  }

  skip(count) {
    check(this.offset + count <= this.bytes.length * 8);
    this.offset += count;
  }

  unsigned() {
    let zeros = 0;
    while (!this.read(1)) check(++zeros <= 30);
    return 2 ** zeros - 1 + this.read(zeros);
  }

  signed() {
    const code = this.unsigned();
    return code & 1 ? (code + 1) / 2 : -code / 2;
  }
}

function scalingList(bits, count) {
  let last = 8;
  let next = 8;
  for (let i = 0; i < count; i++) {
    if (next) next = (last + bits.signed()) & 255;
    if (next) last = next;
  }
}

function skipHrd(bits) {
  const count = bits.unsigned() + 1;
  check(count <= 32);
  bits.skip(8);
  for (let i = 0; i < count; i++) {
    bits.unsigned();
    bits.unsigned();
    bits.skip(1);
  }
  bits.skip(20);
}

function pictureMetadata(bits) {
  if (bits.read(1) && bits.read(8) === 255) bits.skip(32);
  if (bits.read(1)) bits.skip(1);
  const colorSpace = {};
  if (bits.read(1)) {
    bits.skip(3);
    colorSpace.range = bits.read(1) ? 2 : 1;
    if (bits.read(1)) {
      colorSpace.primaries = bits.read(8);
      colorSpace.transfer = bits.read(8);
      colorSpace.matrix = bits.read(8);
    }
  }
  if (bits.read(1)) {
    bits.unsigned();
    bits.unsigned();
  }
  if (bits.read(1)) bits.skip(65);
  const nalHrd = bits.read(1);
  if (nalHrd) skipHrd(bits);
  const vclHrd = bits.read(1);
  if (vclHrd) skipHrd(bits);
  if (nalHrd || vclHrd) bits.skip(1);
  bits.skip(1);
  let reorderDepth;
  if (bits.read(1)) {
    bits.skip(1);
    for (let i = 0; i < 4; i++) bits.unsigned();
    reorderDepth = bits.unsigned();
    const buffers = bits.unsigned();
    check(reorderDepth <= buffers && buffers <= 16);
  }
  return { colorSpace, reorderDepth };
}

function parseSps(nal) {
  const bits = new Bits(nal);
  const profile = bits.read(8);
  bits.skip(16);
  check(bits.unsigned() <= 31);
  let chroma = 1;
  let separateColorPlane = 0;
  if (extendedProfiles.has(profile)) {
    chroma = bits.unsigned();
    check(chroma <= 3);
    if (chroma === 3) separateColorPlane = bits.read(1);
    check(bits.unsigned() <= 6 && bits.unsigned() <= 6);
    bits.skip(1);
    if (bits.read(1)) {
      for (let i = 0; i < (chroma === 3 ? 12 : 8); i++) {
        if (bits.read(1)) scalingList(bits, i < 6 ? 16 : 64);
      }
    }
  }
  check(bits.unsigned() <= 12);
  const order = bits.unsigned();
  check(order <= 2);
  if (order === 0) check(bits.unsigned() <= 12);
  if (order === 1) {
    bits.skip(1);
    bits.signed();
    bits.signed();
    const count = bits.unsigned();
    check(count <= 255);
    for (let i = 0; i < count; i++) bits.signed();
  }
  const references = bits.unsigned();
  check(references <= 16);
  bits.skip(1);
  const codedWidth = 16 * (bits.unsigned() + 1);
  const mapHeight = 16 * (bits.unsigned() + 1);
  const frameScale = 2 - bits.read(1);
  const codedHeight = mapHeight * frameScale;
  if (frameScale === 2) bits.skip(1);
  bits.skip(1);
  const cropArray = separateColorPlane ? 0 : chroma;
  const cropXScale = cropArray === 1 || cropArray === 2 ? 2 : 1;
  const cropYScale = (cropArray === 1 ? 2 : 1) * frameScale;
  let width = codedWidth;
  let height = codedHeight;
  if (bits.read(1)) {
    width -= cropXScale * (bits.unsigned() + bits.unsigned());
    height -= cropYScale * (bits.unsigned() + bits.unsigned());
  }
  check(width > 0 && height > 0);
  return {
    codedWidth, codedHeight, width, height, references,
    ...(bits.read(1) ? pictureMetadata(bits) : {}),
  };
}

function inspectNal(nal, options, result) {
  check(nal.length > 0 && (nal[0] & 0x80) === 0);
  if ((nal[0] & 31) !== 7) return;
  const info = parseSps(nal);
  check(info.codedWidth <= options.codedWidth && info.codedHeight <= options.codedHeight);
  result.referenceDepth = Math.max(result.referenceDepth ?? 0, info.references);
  if (info.reorderDepth !== undefined) result.reorderDepth = Math.max(result.reorderDepth ?? 0, info.reorderDepth);
}

/** Validate container framing and AVC SPS geometry before handing bytes to WebCodecs. */
export function inspectAvcConfig(options) {
  if (!/^avc[13](\.|$)/.test(options.codec)) return;
  const result = {};
  const bytes = options.description;
  if (!bytes?.length) return result;
  check(bytes.length >= 7 && bytes[0] === 1);
  result.lengthSize = (bytes[4] & 3) + 1;
  check(result.lengthSize !== 3);
  let cursor = 6;
  const sequenceCount = bytes[5] & 31;
  check(sequenceCount > 0 || options.codec.startsWith("avc3"));
  for (let i = 0; i < sequenceCount; i++) {
    check(cursor + 2 <= bytes.length);
    const length = bytes[cursor] * 256 + bytes[cursor + 1];
    cursor += 2;
    check(cursor + length <= bytes.length && (bytes[cursor] & 31) === 7);
    inspectNal(bytes.subarray(cursor, cursor + length), options, result);
    cursor += length;
  }
  return result;
}

export function inspectAvcChunk(bytes, options, configuration) {
  const result = {};
  if (configuration.lengthSize) {
    let cursor = 0;
    let nalCount = 0;
    while (cursor < bytes.length) {
      check(++nalCount <= 16384 && cursor + configuration.lengthSize <= bytes.length);
      let length = 0;
      for (let i = 0; i < configuration.lengthSize; i++) length = length * 256 + bytes[cursor++];
      check(cursor + length <= bytes.length);
      inspectNal(bytes.subarray(cursor, cursor + length), options, result);
      cursor += length;
    }
  } else {
    let start = -1;
    let nalCount = 0;
    for (let one = bytes.indexOf(1, 2); one !== -1; one = bytes.indexOf(1, one + 1)) {
      if (bytes[one - 1] || bytes[one - 2]) continue;
      check(++nalCount <= 16384);
      if (start !== -1) {
        let end = one - 2;
        while (end > start && !bytes[end - 1]) end--;
        inspectNal(bytes.subarray(start, end), options, result);
      }
      start = one + 1;
    }
    check(start !== -1);
    inspectNal(bytes.subarray(start), options, result);
  }
  return result;
}
