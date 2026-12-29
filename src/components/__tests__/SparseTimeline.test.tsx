import { act, fireEvent, render, screen } from '@testing-library/react';
import { afterAll, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest';
import { ClipActionBar } from '@/components/ClipActionBar';
import { SparseTimeline, type SparseTimelineProps } from '@/components/SparseTimeline';
import { VideoStage } from '@/components/VideoStage';
import { DEFAULT_APP_CONFIG } from '@/lib/ipc';
import { useAppStore } from '@/store/useAppStore';
import type { MatchManifest, WatermarkConfig } from '@/types/ipc';

function createSampleMatch(): MatchManifest {
  return {
    schema_version: 1,
    match_id: 'match.test.01',
    folder_name: '2026-12-28_20-15-30_Erangel_4K_#3',
    started_at_ms: 1798460130000,
    map_raw: 'Baltic_Main',
    map_name: 'Erangel',
    mode: 'squad-fpp',
    player_name: 'PlayerA',
    kills: 4,
    rank: 3,
    match_duration_sec: 1660,
    clips: [
      {
        id: 'clip_01',
        file: 'clip_01.mp4',
        match_start_sec: 270,
        match_end_sec: 328,
        duration_sec: 58,
        trim_start_sec: 15,
        trim_end_sec: 53,
        selected: true,
        favorite: false,
        events: [
          {
            id: 'evt_1',
            event_type: 'knockout',
            match_time_sec: 300,
            offset_in_clip_sec: 30,
            actor: 'PlayerA',
            target: 'EnemyB',
            self_inflicted: false,
          },
          {
            id: 'evt_2',
            event_type: 'kill',
            match_time_sec: 318,
            offset_in_clip_sec: 48,
            actor: 'PlayerA',
            target: 'EnemyB',
            self_inflicted: false,
          },
        ],
      },
      {
        id: 'clip_02',
        file: 'clip_02.mp4',
        match_start_sec: 1180,
        match_end_sec: 1230,
        duration_sec: 50,
        trim_start_sec: 10,
        trim_end_sec: 42,
        selected: false,
        favorite: true,
        events: [
          {
            id: 'evt_3',
            event_type: 'death',
            match_time_sec: 1210,
            offset_in_clip_sec: 30,
            actor: 'EnemyC',
            target: 'PlayerA',
            self_inflicted: false,
          },
        ],
      },
    ],
  };
}

function renderTimeline(overrides: Partial<SparseTimelineProps> = {}) {
  const props: SparseTimelineProps = {
    match: createSampleMatch(),
    activeClipId: 'clip_01',
    eventFilter: 'all',
    isPlaying: false,
    playheadMatchSec: 302,
    volume: 0.8,
    muted: false,
    zoom: 1,
    onTogglePlay: vi.fn(),
    onSelectClip: vi.fn(),
    onSeek: vi.fn(),
    onToggleSelectClip: vi.fn(),
    onTrimChange: vi.fn(),
    onResetActiveTrim: vi.fn(),
    onFilterChange: vi.fn(),
    onVolumeChange: vi.fn(),
    onToggleMute: vi.fn(),
    onZoomChange: vi.fn(),
    ...overrides,
  };
  const view = render(<SparseTimeline {...props} />);
  return { ...view, props };
}

function dispatchWindowPointer(type: 'pointermove' | 'pointerup', clientX: number) {
  const Ctor = typeof PointerEvent !== 'undefined' ? PointerEvent : MouseEvent;
  act(() => {
    window.dispatchEvent(new Ctor(type, { bubbles: true, clientX }));
  });
}

let playSpy: ReturnType<typeof vi.spyOn> | null = null;
let pauseSpy: ReturnType<typeof vi.spyOn> | null = null;

beforeAll(() => {
  playSpy = vi
    .spyOn(HTMLMediaElement.prototype, 'play')
    .mockImplementation(() => Promise.resolve());
  pauseSpy = vi
    .spyOn(HTMLMediaElement.prototype, 'pause')
    .mockImplementation(() => {});
});

afterAll(() => {
  playSpy?.mockRestore();
  pauseSpy?.mockRestore();
});

describe('SparseTimeline', () => {
  it('never invokes onSeek or onSelectClip when clicking the blackened empty track', () => {
    const { props } = renderTimeline();
    const emptyTrack = screen.getByTestId('empty-track');

    fireEvent.click(emptyTrack);

    expect(props.onSeek).not.toHaveBeenCalled();
    expect(props.onSelectClip).not.toHaveBeenCalled();
  });

  it('invokes onSelectClip when clicking an inactive clip block and onSeek when clicking the active clip', () => {
    const { props } = renderTimeline();

    fireEvent.click(screen.getByTestId('clip-block-clip_02'));
    expect(props.onSelectClip).toHaveBeenCalledWith('clip_02');
    expect(props.onSeek).not.toHaveBeenCalled();

    fireEvent.click(screen.getByTestId('clip-block-clip_01'));
    expect(props.onSeek).toHaveBeenCalledTimes(1);
    expect(props.onSeek).toHaveBeenCalledWith('clip_01', 15, 285);
  });

  it('toggles clip selection via checkbox without propagating to clip click handlers', () => {
    const { props } = renderTimeline();
    const checkbox = screen.getByTestId('clip-checkbox-clip_01');

    fireEvent.click(checkbox);

    expect(props.onToggleSelectClip).toHaveBeenCalledWith('clip_01');
    expect(props.onSeek).not.toHaveBeenCalled();
    expect(props.onSelectClip).not.toHaveBeenCalled();
  });

  it('emits event filter change on chip click and dims non-matching clips', () => {
    const { props, rerender } = renderTimeline({ eventFilter: 'all' });

    fireEvent.click(screen.getByRole('button', { name: '击倒' }));
    expect(props.onFilterChange).toHaveBeenCalledWith('knockout');

    rerender(<SparseTimeline {...props} eventFilter="knockout" />);

    const clip1 = screen.getByTestId('clip-block-clip_01');
    const clip2 = screen.getByTestId('clip-block-clip_02');
    expect(clip1).toHaveAttribute('data-dimmed', 'false');
    expect(clip1.className).not.toContain('opacity-35');
    expect(clip2).toHaveAttribute('data-dimmed', 'true');
    expect(clip2.className).toContain('opacity-35');
  });

  it('commits clamped trim bounds when pointer-dragging active clip trim handles', () => {
    const { props } = renderTimeline();
    const clip1El = screen.getByTestId('clip-block-clip_01');
    vi.spyOn(clip1El, 'getBoundingClientRect').mockReturnValue({
      left: 100,
      right: 300,
      top: 0,
      bottom: 44,
      width: 200,
      height: 44,
      x: 100,
      y: 0,
      toJSON: () => ({}),
    });

    const startHandle = screen.getByTestId('trim-handle-start-clip_01');
    fireEvent.pointerDown(startHandle, { clientX: 150 });
    // Drag past end handle (clientX=350 -> localSec > 58 -> clamps to trim_end - 1 = 52)
    dispatchWindowPointer('pointermove', 350);
    dispatchWindowPointer('pointerup', 350);

    expect(props.onTrimChange).toHaveBeenCalledWith('clip_01', 52, 53);
  });

  it('renders adaptive time ruler labels and scales track container width with zoom', () => {
    const { rerender, props } = renderTimeline({ zoom: 1 });

    expect(screen.getByTestId('timeline-clock')).toHaveTextContent('05:02 / 27:40');
    expect(screen.getByTestId('timeline-ruler')).toHaveTextContent('0m');
    expect(screen.getByTestId('timeline-ruler')).toHaveTextContent('5m');
    expect(screen.getByTestId('timeline-ruler')).toHaveTextContent('25m');
    expect(screen.getByTestId('timeline-zoom-canvas')).toHaveStyle({ width: '100%' });

    rerender(<SparseTimeline {...props} zoom={4} />);
    expect(screen.getByTestId('timeline-zoom-canvas')).toHaveStyle({ width: '400%' });
  });
});

describe('VideoStage', () => {
  const sampleClip = createSampleMatch().clips[0];

  const baseWatermark: WatermarkConfig = {
    enabled: true,
    mode: 'text',
    text: 'PUBG高光',
    font_size: 28,
    color: '#F5A623',
    font_path: null,
    image_path: null,
    scale_percent: 14,
    position: 'bottom_right',
    margin_x: 24,
    margin_y: 20,
    opacity: 0.8,
  };

  it('renders live CSS text and image watermark overlays with pointer-events-none', () => {
    const { rerender } = render(
      <VideoStage
        clip={sampleClip}
        matchFolder="2026-12-28_20-15-30_Erangel_4K_#3"
        clipsDir="/clips"
        watermark={baseWatermark}
        watermarkImagePath={null}
        isPlaying={false}
        volume={1}
        muted={false}
        onPlayingChange={vi.fn()}
      />,
    );

    const overlay = screen.getByTestId('watermark-overlay');
    expect(overlay.className).toContain('pointer-events-none');
    expect(overlay).toHaveStyle({
      bottom: '20px',
      right: '24px',
      opacity: '0.8',
    });
    expect(overlay).toHaveTextContent('PUBG高光');

    rerender(
      <VideoStage
        clip={sampleClip}
        matchFolder="2026-12-28_20-15-30_Erangel_4K_#3"
        clipsDir="/clips"
        watermark={{
          ...baseWatermark,
          mode: 'image',
          position: 'top_left',
          scale_percent: 16,
          image_path: './assets/watermark.png',
        }}
        watermarkImagePath="/app/assets/watermark.png"
        isPlaying={false}
        volume={1}
        muted={false}
        onPlayingChange={vi.fn()}
      />,
    );

    const imgOverlay = screen.getByTestId('watermark-overlay');
    expect(imgOverlay).toHaveStyle({
      top: '20px',
      left: '24px',
      width: '16%',
    });
    const img = screen.getByAltText('水印预览');
    expect(img).toHaveAttribute('src', '/app/assets/watermark.png');
  });

  it('triggers onClipEnded when playback reaches clip.trim_end_sec', () => {
    const onClipEnded = vi.fn();
    render(
      <VideoStage
        clip={sampleClip}
        matchFolder="2026-12-28_20-15-30_Erangel_4K_#3"
        clipsDir="/clips"
        watermark={{ ...baseWatermark, enabled: false }}
        watermarkImagePath={null}
        isPlaying={true}
        volume={1}
        muted={false}
        onPlayingChange={vi.fn()}
        onClipEnded={onClipEnded}
      />,
    );

    expect(screen.queryByTestId('watermark-overlay')).not.toBeInTheDocument();

    const video = screen.getByTestId('video-stage-player') as HTMLVideoElement;
    Object.defineProperty(video, 'currentTime', {
      value: 53.0,
      writable: true,
      configurable: true,
    });
    fireEvent.timeUpdate(video);

    expect(onClipEnded).toHaveBeenCalledTimes(1);
  });

  it('calls onPlayingChange(false) when onClipEnded is omitted at trim_end_sec or onEnded', () => {
    const onPlayingChange = vi.fn();
    const { rerender } = render(
      <VideoStage
        clip={sampleClip}
        matchFolder="2026-12-28_20-15-30_Erangel_4K_#3"
        clipsDir="/clips"
        watermark={null}
        watermarkImagePath={null}
        isPlaying={true}
        volume={1}
        muted={false}
        onPlayingChange={onPlayingChange}
      />,
    );

    const video = screen.getByTestId('video-stage-player') as HTMLVideoElement;
    Object.defineProperty(video, 'currentTime', {
      value: 53.0,
      writable: true,
      configurable: true,
    });
    fireEvent.timeUpdate(video);
    expect(onPlayingChange).toHaveBeenCalledWith(false);

    onPlayingChange.mockClear();
    rerender(
      <VideoStage
        clip={{ ...sampleClip, id: 'clip_02', file: 'clip_02.mp4' }}
        matchFolder="2026-12-28_20-15-30_Erangel_4K_#3"
        clipsDir="/clips"
        watermark={null}
        watermarkImagePath={null}
        isPlaying={true}
        volume={1}
        muted={false}
        onPlayingChange={onPlayingChange}
      />,
    );

    const video2 = screen.getByTestId('video-stage-player') as HTMLVideoElement;
    fireEvent.ended(video2);
    expect(onPlayingChange).toHaveBeenCalledWith(false);
  });
});

describe('ClipActionBar', () => {
  const initialActions = {
    toggleClipFavorite: useAppStore.getState().toggleClipFavorite,
    deleteClip: useAppStore.getState().deleteClip,
    applyRetainWindow: useAppStore.getState().applyRetainWindow,
    startExport: useAppStore.getState().startExport,
  };
  const toggleClipFavorite = vi.fn().mockResolvedValue(undefined);
  const deleteClip = vi.fn().mockResolvedValue(undefined);
  const applyRetainWindow = vi.fn().mockResolvedValue(undefined);
  const startExport = vi.fn().mockResolvedValue(undefined);

  beforeEach(() => {
    vi.clearAllMocks();
    const match = createSampleMatch();
    useAppStore.setState({
      matches: [match],
      activeMatchFolder: match.folder_name,
      activeClipId: 'clip_01',
      config: structuredClone(DEFAULT_APP_CONFIG),
      exportJob: null,
      exportAudioMode: 'all',
      toggleClipFavorite,
      deleteClip,
      applyRetainWindow,
      startExport,
    });
  });

  afterAll(() => {
    useAppStore.setState(initialActions);
  });

  it('renders active clip summary, toggles favorite, confirms delete, applies retain window, and exports selected clips', async () => {
    render(<ClipActionBar />);

    expect(screen.getByTestId('active-clip-title')).toHaveTextContent(
      '击倒 + 击杀(04:45 - 05:23)',
    );
    expect(screen.getByTestId('selected-summary')).toHaveTextContent('已选 1 段 · 00:38');

    await act(async () => {
      fireEvent.click(screen.getByRole('button', { name: '收藏片段' }));
    });
    expect(toggleClipFavorite).toHaveBeenCalledWith(
      '2026-12-28_20-15-30_Erangel_4K_#3',
      'clip_01',
    );

    fireEvent.click(screen.getByRole('button', { name: '删除当前片段' }));
    expect(deleteClip).not.toHaveBeenCalled();
    await act(async () => {
      fireEvent.click(screen.getByRole('button', { name: '确认删除片段' }));
    });
    expect(deleteClip).toHaveBeenCalledWith(
      '2026-12-28_20-15-30_Erangel_4K_#3',
      'clip_01',
    );

    const preInput = screen.getByLabelText('合并保留前秒数');
    fireEvent.change(preInput, { target: { value: '12' } });
    await act(async () => {
      fireEvent.keyDown(preInput, { key: 'Enter' });
    });
    expect(applyRetainWindow).toHaveBeenCalledWith(
      '2026-12-28_20-15-30_Erangel_4K_#3',
      12,
      5,
    );

    await act(async () => {
      fireEvent.click(screen.getByTestId('export-match-btn'));
    });
    expect(startExport).toHaveBeenCalledWith(
      'Erangel',
      [
        {
          match_folder: '2026-12-28_20-15-30_Erangel_4K_#3',
          clip_id: 'clip_01',
          trim_start_sec: 15,
          trim_end_sec: 53,
        },
      ],
      'all',
    );
  });

  it('disables export CTA when no clips are selected', () => {
    const match = createSampleMatch();
    match.clips = match.clips.map((c) => ({ ...c, selected: false }));
    useAppStore.setState({ matches: [match] });

    render(<ClipActionBar />);

    expect(screen.getByTestId('selected-summary')).toHaveTextContent('已选 0 段 · 00:00');
    expect(screen.getByTestId('export-match-btn')).toBeDisabled();
  });
});
