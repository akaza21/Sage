export function triggerBlobDownload(filename: string, blob: Blob): void {
  const url = URL.createObjectURL(blob);
  const link = document.createElement("a");
  link.href = url;
  link.download = filename;
  link.style.display = "none";
  document.body.appendChild(link);
  link.click();
  link.remove();
  window.setTimeout(() => URL.revokeObjectURL(url), 1000);
}

export async function exportSvgToPng(
  svgMarkup: string,
  width: number,
  height: number,
  filename: string,
): Promise<void> {
  const scale = 2;
  const safeWidth = Math.max(1, Math.min(4096, Math.ceil(width)));
  const safeHeight = Math.max(1, Math.min(4096, Math.ceil(height)));
  const svgBlob = new Blob([svgMarkup], {
    type: "image/svg+xml;charset=utf-8",
  });
  const url = URL.createObjectURL(svgBlob);
  try {
    const image = await new Promise<HTMLImageElement>((resolve, reject) => {
      const img = new Image();
      img.onload = () => resolve(img);
      img.onerror = () => reject(new Error("Could not rasterize SVG to PNG."));
      img.src = url;
    });
    const canvas = document.createElement("canvas");
    canvas.width = safeWidth * scale;
    canvas.height = safeHeight * scale;
    const context = canvas.getContext("2d");
    if (!context) throw new Error("Canvas 2D context unavailable.");
    context.fillStyle = "#111114";
    context.fillRect(0, 0, canvas.width, canvas.height);
    context.scale(scale, scale);
    context.drawImage(image, 0, 0, safeWidth, safeHeight);
    const pngBlob = await new Promise<Blob>((resolve, reject) => {
      canvas.toBlob(
        (blob) =>
          blob ? resolve(blob) : reject(new Error("PNG encoding failed.")),
        "image/png",
      );
    });
    triggerBlobDownload(filename, pngBlob);
  } finally {
    URL.revokeObjectURL(url);
  }
}
