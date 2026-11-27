const WAV_HEADER_BYTES = 44;

/** Extract PCM payload from a standard 44-byte PCM WAV produced by native capture. */
export function extractPcmFromWav(bytes: Uint8Array): Uint8Array {
  if (bytes.length <= WAV_HEADER_BYTES) {
    return new Uint8Array();
  }
  if (
    bytes[0] !== 0x52 ||
    bytes[1] !== 0x49 ||
    bytes[2] !== 0x46 ||
    bytes[3] !== 0x46
  ) {
    return bytes.slice();
  }
  return bytes.subarray(WAV_HEADER_BYTES);
}

export function wrapPcmAsWav(pcm: Uint8Array, sampleRate = 16000): Blob {
  const dataSize = pcm.length;
  const header = new ArrayBuffer(WAV_HEADER_BYTES);
  const view = new DataView(header);

  const writeAscii = (offset: number, value: string) => {
    for (let i = 0; i < value.length; i += 1) {
      view.setUint8(offset + i, value.charCodeAt(i));
    }
  };

  writeAscii(0, "RIFF");
  view.setUint32(4, 36 + dataSize, true);
  writeAscii(8, "WAVE");
  writeAscii(12, "fmt ");
  view.setUint32(16, 16, true);
  view.setUint16(20, 1, true);
  view.setUint16(22, 1, true);
  view.setUint32(24, sampleRate, true);
  view.setUint32(28, sampleRate * 2, true);
  view.setUint16(32, 2, true);
  view.setUint16(34, 16, true);
  writeAscii(36, "data");
  view.setUint32(40, dataSize, true);

  return new Blob([header, pcm.slice()], { type: "audio/wav" });
}

export function mergeWavBlobs(chunks: Blob[], sampleRate = 16000): Promise<Blob> {
  return Promise.all(chunks.map((chunk) => chunk.arrayBuffer())).then((buffers) => {
    const pcmParts: Uint8Array[] = [];
    let total = 0;
    for (const buffer of buffers) {
      const pcm = extractPcmFromWav(new Uint8Array(buffer));
      if (pcm.length === 0) continue;
      pcmParts.push(pcm);
      total += pcm.length;
    }
    const merged = new Uint8Array(total);
    let offset = 0;
    for (const pcm of pcmParts) {
      merged.set(pcm, offset);
      offset += pcm.length;
    }
    return wrapPcmAsWav(merged, sampleRate);
  });
}
