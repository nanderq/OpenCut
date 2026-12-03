import {
	VisualNode,
	type ResolvedVisualSourceNodeState,
	type VisualNodeParams,
} from "./visual-node";

export interface ImageNodeParams extends VisualNodeParams {
	url: string;
	maxSourceSize?: number;
}

export interface AnimatedImageFrame {
	canvas: OffscreenCanvas;
	/** Frame start offset within one loop, in seconds. */
	start: number;
}

export interface CachedImageSource {
	source: HTMLImageElement | OffscreenCanvas;
	width: number;
	height: number;
	/** Present for animated images (GIF, animated WebP/PNG). Plays on a loop. */
	animation?: {
		frames: AnimatedImageFrame[];
		loopDuration: number;
	};
}

const ANIMATABLE_IMAGE_TYPES = new Set([
	"image/gif",
	"image/webp",
	"image/png",
	"image/apng",
]);

function fitWithin(
	width: number,
	height: number,
	maxSourceSize?: number,
): { width: number; height: number } {
	if (!maxSourceSize || (width <= maxSourceSize && height <= maxSourceSize)) {
		return { width, height };
	}
	const scale = Math.min(maxSourceSize / width, maxSourceSize / height);
	return {
		width: Math.round(width * scale),
		height: Math.round(height * scale),
	};
}

async function sniffAnimatableImageType(blob: Blob): Promise<string | null> {
	const bytes = new Uint8Array(await blob.slice(0, 12).arrayBuffer());
	const ascii = (start: number, end: number) =>
		String.fromCharCode(...bytes.subarray(start, end));
	if (ascii(0, 4) === "GIF8") return "image/gif";
	if (ascii(0, 4) === "RIFF" && ascii(8, 12) === "WEBP") return "image/webp";
	if (bytes[0] === 0x89 && ascii(1, 4) === "PNG") return "image/png";
	return null;
}

async function decodeAnimatedImage(
	url: string,
	maxSourceSize?: number,
): Promise<CachedImageSource | null> {
	if (typeof ImageDecoder === "undefined") return null;

	let blob: Blob;
	try {
		blob = await (await fetch(url)).blob();
	} catch {
		return null;
	}
	// Files restored from OPFS have no MIME type, so sniff the header.
	const type = ANIMATABLE_IMAGE_TYPES.has(blob.type)
		? blob.type
		: await sniffAnimatableImageType(blob);
	if (!type) return null;
	if (!(await ImageDecoder.isTypeSupported(type))) return null;

	const decoder = new ImageDecoder({ data: blob.stream(), type });
	try {
		await decoder.tracks.ready;
		const track = decoder.tracks.selectedTrack;
		if (!track?.animated) return null;
		await decoder.completed;
		const frameCount = track.frameCount;
		if (frameCount <= 1) return null;

		const frames: AnimatedImageFrame[] = [];
		let start = 0;
		let size: { width: number; height: number } | null = null;

		for (let frameIndex = 0; frameIndex < frameCount; frameIndex++) {
			const { image } = await decoder.decode({ frameIndex });
			try {
				size ??= fitWithin(
					image.displayWidth,
					image.displayHeight,
					maxSourceSize,
				);
				const canvas = new OffscreenCanvas(size.width, size.height);
				canvas.getContext("2d")?.drawImage(image, 0, 0, size.width, size.height);
				frames.push({ canvas, start });
				// Browsers treat very short GIF delays as 100ms; match that.
				const durationMicros = image.duration ?? 0;
				const seconds = durationMicros / 1_000_000;
				start += seconds > 0.01 ? seconds : 0.1;
			} finally {
				image.close();
			}
		}

		if (!size || frames.length === 0) return null;
		return {
			source: frames[0].canvas,
			width: size.width,
			height: size.height,
			animation: { frames, loopDuration: start },
		};
	} catch {
		return null;
	} finally {
		decoder.close();
	}
}

/** Returns the frame to draw at `seconds` into the clip, looping animated images. */
export function getImageFrameAt(
	image: CachedImageSource,
	seconds: number,
): HTMLImageElement | OffscreenCanvas {
	const animation = image.animation;
	if (!animation || animation.loopDuration <= 0) return image.source;

	const t =
		((seconds % animation.loopDuration) + animation.loopDuration) %
		animation.loopDuration;
	const { frames } = animation;
	let low = 0;
	let high = frames.length - 1;
	while (low < high) {
		const mid = (low + high + 1) >> 1;
		if (frames[mid].start <= t) low = mid;
		else high = mid - 1;
	}
	return frames[low].canvas;
}

const imageSourceCache = new Map<string, Promise<CachedImageSource>>();

export function loadImageSource(
	url: string,
	maxSourceSize?: number,
): Promise<CachedImageSource> {
	const cacheKey = `${url}::${maxSourceSize ?? "full"}`;

	const cached = imageSourceCache.get(cacheKey);
	if (cached) return cached;

	const promise = (async (): Promise<CachedImageSource> => {
		const animated = await decodeAnimatedImage(url, maxSourceSize);
		if (animated) return animated;

		const image = new Image();

		await new Promise<void>((resolve, reject) => {
			image.onload = () => resolve();
			image.onerror = () => reject(new Error("Image load failed"));
			image.src = url;
		});

		const naturalWidth = image.naturalWidth;
		const naturalHeight = image.naturalHeight;
		const exceedsLimit =
			maxSourceSize &&
			(naturalWidth > maxSourceSize || naturalHeight > maxSourceSize);

		if (exceedsLimit) {
			const scale = Math.min(
				maxSourceSize / naturalWidth,
				maxSourceSize / naturalHeight,
			);
			const scaledWidth = Math.round(naturalWidth * scale);
			const scaledHeight = Math.round(naturalHeight * scale);

			const offscreen = new OffscreenCanvas(scaledWidth, scaledHeight);
			const ctx = offscreen.getContext("2d");

			if (ctx) {
				ctx.drawImage(image, 0, 0, scaledWidth, scaledHeight);
				return { source: offscreen, width: scaledWidth, height: scaledHeight };
			}
		}

		return { source: image, width: naturalWidth, height: naturalHeight };
	})();

	imageSourceCache.set(cacheKey, promise);
	return promise;
}

export class ImageNode extends VisualNode<
	ImageNodeParams,
	ResolvedVisualSourceNodeState
> {}
