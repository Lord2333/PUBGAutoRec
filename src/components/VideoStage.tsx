import { useEffect, useMemo, useRef, useState } from 'react';
import type { CSSProperties } from 'react';
import { AlertCircle, Film, Play } from 'lucide-react';
import { joinPath, toAssetUrl } from '@/lib/ipc';
import type { MatchClip, WatermarkConfig, WatermarkPosition } from '@/types/ipc';

export interface VideoStageProps {
  clip: MatchClip | null;
  matchFolder: string | null;
  clipsDir: string | null;
  watermark: WatermarkConfig | null;
  watermarkImagePath: string | null;
  isPlaying: boolean;
  volume: number;
  muted: boolean;
  seekRequestSec?: number | null;
  onPlayingChange: (playing: boolean) => void;
  onLocalTimeUpdate?: (localSec: number) => void;
  onClipEnded?: () => void;
}

function getWatermarkPositionStyle(
  position: WatermarkPosition,
  marginX: number,
  marginY: number,
): CSSProperties {
  const safeX = Number.isFinite(marginX) ? Math.max(0, marginX) : 24;
  const safeY = Number.isFinite(marginY) ? Math.max(0, marginY) : 24;
  switch (position) {
    case 'top_left':
      return { top: `${safeY}px`, left: `${safeX}px` };
    case 'top_right':
      return { top: `${safeY}px`, right: `${safeX}px` };
    case 'bottom_left':
      return { bottom: `${safeY}px`, left: `${safeX}px` };
    case 'bottom_right':
    default:
      return { bottom: `${safeY}px`, right: `${safeX}px` };
  }
}

export function VideoStage({
  clip,
  matchFolder,
  clipsDir,
  watermark,
  watermarkImagePath,
  isPlaying,
  volume,
  muted,
  seekRequestSec = null,
  onPlayingChange,
  onLocalTimeUpdate,
  onClipEnded,
}: VideoStageProps) {
  const videoRef = useRef<HTMLVideoElement | null>(null);
  const endedFiredRef = useRef(false);
  const pendingSeekRef = useRef<number | null>(null);
  const [mediaError, setMediaError] = useState<string | null>(null);
  const [watermarkImgError, setWatermarkImgError] = useState(false);

  const videoSrc = useMemo(() => {
    if (!clip || !matchFolder || !clipsDir) {
      return null;
    }
    return toAssetUrl(joinPath(clipsDir, matchFolder, clip.file));
  }, [clip, matchFolder, clipsDir]);

  const resolvedWatermarkImgSrc = useMemo(() => {
    if (!watermark || !watermark.enabled || watermark.mode !== 'image') {
      return null;
    }
    const rawPath = watermarkImagePath || watermark.image_path;
    if (!rawPath) {
      return null;
    }
    return toAssetUrl(rawPath);
  }, [watermark, watermarkImagePath]);

  // Reset media error & ended latch when clip source changes
  useEffect(() => {
    setMediaError(null);
    endedFiredRef.current = false;
    if (clip) {
      const target =
        seekRequestSec !== null && Number.isFinite(seekRequestSec)
          ? Math.max(0, Math.min(clip.duration_sec, seekRequestSec))
          : clip.trim_start_sec;
      pendingSeekRef.current = target;
    } else {
      pendingSeekRef.current = null;
    }
  }, [videoSrc, clip?.id]);

  // Reset watermark image load error when source changes
  useEffect(() => {
    setWatermarkImgError(false);
  }, [resolvedWatermarkImgSrc]);

  // Sync volume & mute to <video>
  useEffect(() => {
    const video = videoRef.current;
    if (!video) return;
    video.volume = Number.isFinite(volume) ? Math.max(0, Math.min(1, volume)) : 1;
    video.muted = muted;
  }, [volume, muted, videoSrc]);

  // Handle explicit seek requests from timeline
  useEffect(() => {
    const video = videoRef.current;
    if (!clip || seekRequestSec === null || !Number.isFinite(seekRequestSec)) {
      return;
    }
    const clamped = Math.max(0, Math.min(clip.duration_sec, seekRequestSec));
    endedFiredRef.current = false;
    pendingSeekRef.current = clamped;
    if (video && video.readyState >= 1) {
      video.currentTime = clamped;
      pendingSeekRef.current = null;
      onLocalTimeUpdate?.(clamped);
    }
  }, [seekRequestSec, clip?.id, clip?.duration_sec]);

  // Keep paused frame inside trim bounds when user drags trim handles
  useEffect(() => {
    const video = videoRef.current;
    if (!video || !clip) return;
    endedFiredRef.current = false;
    if (video.readyState >= 1) {
      if (video.currentTime < clip.trim_start_sec - 0.05) {
        video.currentTime = clip.trim_start_sec;
        onLocalTimeUpdate?.(clip.trim_start_sec);
      } else if (video.currentTime > clip.trim_end_sec + 0.05) {
        video.currentTime = clip.trim_end_sec;
        onLocalTimeUpdate?.(clip.trim_end_sec);
      }
    }
  }, [clip?.trim_start_sec, clip?.trim_end_sec]);

  // Sync play / pause state
  useEffect(() => {
    const video = videoRef.current;
    if (!video || !clip || !videoSrc) return;

    if (isPlaying) {
      endedFiredRef.current = false;
      if (
        video.readyState >= 1 &&
        (video.currentTime < clip.trim_start_sec - 0.05 ||
          video.currentTime >= clip.trim_end_sec - 0.05)
      ) {
        video.currentTime = clip.trim_start_sec;
      }
      if (typeof video.play === 'function') {
        try {
          const playResult = video.play();
          if (playResult && typeof playResult.catch === 'function') {
            playResult.catch(() => {
              onPlayingChange(false);
            });
          }
        } catch {
          onPlayingChange(false);
        }
      }
    } else if (!video.paused && typeof video.pause === 'function') {
      try {
        video.pause();
      } catch {
        // Ignore non-browser test environments
      }
    }
  }, [isPlaying, videoSrc, clip?.id]);

  const handleLoadedMetadata = () => {
    const video = videoRef.current;
    if (!video || !clip) return;

    const initialSeek =
      pendingSeekRef.current !== null ? pendingSeekRef.current : clip.trim_start_sec;
    pendingSeekRef.current = null;

    const clamped = Math.max(0, Math.min(clip.duration_sec, initialSeek));
    video.currentTime = clamped;
    onLocalTimeUpdate?.(clamped);

    if (isPlaying && typeof video.play === 'function') {
      try {
        const playResult = video.play();
        if (playResult && typeof playResult.catch === 'function') {
          playResult.catch(() => {
            onPlayingChange(false);
          });
        }
      } catch {
        onPlayingChange(false);
      }
    }
  };

  const handleTimeUpdate = () => {
    const video = videoRef.current;
    if (!video || !clip) return;

    const current = video.currentTime;
    onLocalTimeUpdate?.(current);

    if (!isPlaying) {
      return;
    }

    if (current < clip.trim_start_sec - 0.05) {
      video.currentTime = clip.trim_start_sec;
      return;
    }

    if (
      clip.trim_end_sec > clip.trim_start_sec &&
      current >= clip.trim_end_sec - 0.04 &&
      !endedFiredRef.current
    ) {
      endedFiredRef.current = true;
      if (!video.paused && typeof video.pause === 'function') {
        try {
          video.pause();
        } catch {
          // Ignore non-browser test environments
        }
      }
      video.currentTime = clip.trim_end_sec;
      if (onClipEnded) {
        onClipEnded();
      } else {
        onPlayingChange(false);
      }
    }
  };

  const handleEnded = () => {
    if (!endedFiredRef.current) {
      endedFiredRef.current = true;
      if (onClipEnded) {
        onClipEnded();
      } else {
        onPlayingChange(false);
      }
    }
  };

  const handleStageClick = () => {
    if (!clip || !videoSrc || mediaError) return;
    onPlayingChange(!isPlaying);
  };

  const showWatermark =
    Boolean(watermark && watermark.enabled) &&
    ((watermark?.mode === 'text' && watermark.text.trim().length > 0) ||
      (watermark?.mode === 'image' && Boolean(resolvedWatermarkImgSrc) && !watermarkImgError));

  const watermarkStyle: CSSProperties | undefined = watermark
    ? {
        ...getWatermarkPositionStyle(watermark.position, watermark.margin_x, watermark.margin_y),
        opacity: Number.isFinite(watermark.opacity)
          ? Math.max(0, Math.min(1, watermark.opacity))
          : 0.75,
        ...(watermark.mode === 'image'
          ? { width: `${Math.max(3, Math.min(60, watermark.scale_percent))}%` }
          : {}),
      }
    : undefined;

  return (
    <div
      className="relative flex flex-1 min-h-0 w-full items-center justify-center overflow-hidden bg-[#06070A]"
      style={{ containerType: 'size' }}
      data-testid="video-stage"
    >
      <div
        className="group relative aspect-video bg-black overflow-hidden flex items-center justify-center shadow-[0_0_40px_rgba(0,0,0,0.7)]"
        style={{
          width: 'min(100cqw, calc(100cqh * 16 / 9))',
          height: 'min(100cqh, calc(100cqw * 9 / 16))',
        }}
        onClick={handleStageClick}
      >
        {!clip || !videoSrc ? (
          <div className="flex flex-col items-center justify-center gap-2.5 text-slate-500 select-none">
            <Film className="w-10 h-10 opacity-45" />
            <span className="text-xs tracking-wide">暂无可预览片段</span>
          </div>
        ) : mediaError ? (
          <div className="flex flex-col items-center justify-center gap-2 px-6 text-center text-slate-400 select-none">
            <AlertCircle className="w-8 h-8 text-amber-400/80" />
            <div className="text-sm font-medium text-slate-200">视频片段无法加载</div>
            <div className="text-xs text-slate-500 font-mono break-all max-w-md">{mediaError}</div>
          </div>
        ) : (
          <>
            <video
              ref={videoRef}
              key={videoSrc}
              src={videoSrc}
              playsInline
              preload="metadata"
              onLoadedMetadata={handleLoadedMetadata}
              onTimeUpdate={handleTimeUpdate}
              onEnded={handleEnded}
              onError={() => setMediaError(clip.file)}
              className="h-full w-full object-contain bg-black cursor-pointer"
              data-testid="video-stage-player"
            />

            {!isPlaying && (
              <div className="pointer-events-none absolute inset-0 flex items-center justify-center opacity-0 group-hover:opacity-100 transition-opacity duration-150">
                <div className="flex h-12 w-12 items-center justify-center rounded-full bg-black/55 border border-white/15 backdrop-blur-xs text-white shadow-lg">
                  <Play className="w-5 h-5 translate-x-0.5 fill-white" />
                </div>
              </div>
            )}
          </>
        )}

        {showWatermark && watermark && watermarkStyle && (
          <div
            data-testid="watermark-overlay"
            className="pointer-events-none select-none absolute z-20"
            style={watermarkStyle}
          >
            {watermark.mode === 'text' ? (
              <span
                className="block font-semibold tracking-tight leading-tight whitespace-pre-wrap"
                style={{
                  fontSize: `${Math.max(10, Math.min(120, watermark.font_size))}px`,
                  color: watermark.color || '#FFFFFF',
                  textShadow: '2px 2px 4px rgba(0, 0, 0, 0.75)',
                }}
              >
                {watermark.text}
              </span>
            ) : (
              resolvedWatermarkImgSrc && (
                <img
                  src={resolvedWatermarkImgSrc}
                  alt="水印预览"
                  draggable={false}
                  onError={() => setWatermarkImgError(true)}
                  className="block w-full h-auto object-contain"
                />
              )
            )}
          </div>
        )}
      </div>
    </div>
  );
}
