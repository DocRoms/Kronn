// Modality detection for an attachment.
//
// Replaces the previous image-only predicate: the carousel has to walk images
// AND videos in one sequence, so a boolean "is it an image" no longer answers
// the question being asked.

import type { Asset, ContextFile } from '../types/generated';

export type MediaKind = 'image' | 'video' | 'model' | 'other';

const IMAGE_EXTENSIONS = /\.(?:png|jpe?g|gif|webp|svg|bmp|tiff?|ico|avif)$/i;
const VIDEO_EXTENSIONS = /\.(?:mp4|webm|mov|m4v|ogv)$/i;
const TEXT_EXTENSIONS = /\.(?:txt|log|json|jsonl|ndjson|csv|tsv|yaml|yml|toml|xml|html?|css|js|ts|tsx|jsx|py|rs|sh|sql|ini|conf)$/i;
const BINARY_DOCUMENT_EXTENSIONS = /\.(?:zip|7z|rar|tar|gz|bz2|xz|zst|pdf|docx?|xlsx?|pptx?)$/i;

/**
 * A file the browser can display inline needs its bytes on disk. Extensions
 * remain a fallback: legacy rows were stored with `mime_type=text/plain`.
 */
export function mediaKind(file: ContextFile): MediaKind {
  if (!file.disk_path) return 'other';
  if (file.mime_type.startsWith('image/') || IMAGE_EXTENSIONS.test(file.filename)) return 'image';
  if (file.mime_type.startsWith('video/') || VIDEO_EXTENSIONS.test(file.filename)) return 'video';
  if (file.mime_type === 'model/gltf-binary' || /\.glb$/i.test(file.filename)) return 'model';
  return 'other';
}

/** True when the file belongs in the carousel at all. */
export function isViewableMedia(file: ContextFile): boolean {
  return mediaKind(file) !== 'other';
}

const MARKDOWN_EXTENSIONS = /\.(?:md|markdown)$/i;

/** Older Markdown attachments carry text/plain, so keep the filename fallback. */
export function isMarkdownAttachment(file: ContextFile): boolean {
  return MARKDOWN_EXTENSIONS.test(file.filename)
    || /^text\/(?:x-)?markdown$/i.test(file.mime_type.split(';')[0]?.trim() ?? '');
}

/** Text previews include Markdown and escaped source such as HTML and XML. */
export function isTextAttachment(file: ContextFile): boolean {
  if (!file.disk_path || isViewableMedia(file) || BINARY_DOCUMENT_EXTENSIONS.test(file.filename)) return false;
  const mime = file.mime_type.split(';')[0]?.trim().toLowerCase() ?? '';
  return mime.startsWith('text/')
    || /^application\/(?:json|[\w.+-]+\+json|x-ndjson|xml|[\w.+-]+\+xml|yaml|x-yaml|toml|javascript)$/.test(mime)
    || MARKDOWN_EXTENSIONS.test(file.filename)
    || TEXT_EXTENSIONS.test(file.filename);
}

export function isPreviewableAttachment(file: ContextFile): boolean {
  return isViewableMedia(file) || isTextAttachment(file);
}

/** Kept for the thumbnail path, which still treats images specially. */
export function isImageFile(file: ContextFile): boolean {
  return mediaKind(file) === 'image';
}

export function isVideoFile(file: ContextFile): boolean {
  return mediaKind(file) === 'video';
}

export function isModelFile(file: ContextFile): boolean {
  return mediaKind(file) === 'model';
}

/** The same question for a file of the library, whose type was read from its bytes. */
export type AssetKind = 'image' | 'video' | 'audio' | 'model' | 'file';

export function assetKind(asset: Pick<Asset, 'media_type'>): AssetKind {
  const type = asset.media_type;
  if (type.startsWith('image/')) return 'image';
  if (type.startsWith('video/')) return 'video';
  if (type.startsWith('audio/')) return 'audio';
  if (type.startsWith('model/')) return 'model';
  return 'file';
}
