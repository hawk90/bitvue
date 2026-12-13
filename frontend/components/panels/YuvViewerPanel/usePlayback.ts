/**
 * Player playback: play/pause, speed and loop, stepping one frame per
 * `TIMING.AUTO_PLAY_INTERVAL / speed` ms through `onFrameChange`.
 */

import { useCallback, useEffect, useRef, useState } from "react";
import { TIMING } from "../../../constants/ui";

interface UsePlaybackOptions {
  currentFrameIndex: number;
  totalFrames: number;
  onFrameChange: (frameIndex: number) => void;
}

export function usePlayback({
  currentFrameIndex,
  totalFrames,
  onFrameChange,
}: UsePlaybackOptions) {
  const [isPlaying, setIsPlaying] = useState(false);
  const [isLooping, setIsLooping] = useState(false);
  const [playbackSpeed, setPlaybackSpeed] = useState(1);
  const playbackTimerRef = useRef<number | null>(null);

  // Playback control
  const togglePlay = useCallback(() => {
    setIsPlaying((prev) => !prev);
  }, []);

  const toggleLoop = useCallback(() => setIsLooping((v) => !v), []);

  // Handle playback with timer
  useEffect(() => {
    if (!isPlaying) {
      if (playbackTimerRef.current) {
        clearTimeout(playbackTimerRef.current);
        playbackTimerRef.current = null;
      }
      return;
    }

    const interval = TIMING.AUTO_PLAY_INTERVAL / playbackSpeed;
    playbackTimerRef.current = setTimeout(() => {
      if (currentFrameIndex < totalFrames - 1) {
        onFrameChange(currentFrameIndex + 1);
      } else if (isLooping) {
        onFrameChange(0);
      } else {
        setIsPlaying(false);
      }
    }, interval) as unknown as number;

    return () => {
      if (playbackTimerRef.current) {
        clearTimeout(playbackTimerRef.current);
      }
    };
  }, [
    isPlaying,
    isLooping,
    currentFrameIndex,
    totalFrames,
    playbackSpeed,
    onFrameChange,
  ]);

  // Cleanup on unmount
  useEffect(() => {
    return () => {
      if (playbackTimerRef.current) {
        clearTimeout(playbackTimerRef.current);
      }
    };
  }, []);

  return {
    isPlaying,
    playbackSpeed,
    setPlaybackSpeed,
    togglePlay,
    toggleLoop,
  };
}
