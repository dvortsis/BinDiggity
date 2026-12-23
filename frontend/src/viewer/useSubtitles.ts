import { useCallback, useEffect, useRef, useState } from "react";
import type { ApiClient } from "../api";
import type { DecimalId, SubtitleListDto } from "../contracts";
import { languageCode, saveLanguage, savedLanguage, trackFor } from "./subtitles";

/** The subtitles of one video, and the chosen one. Nothing is downloaded to find them until the menu opens. */
export function useSubtitles(client: ApiClient, fileId: DecimalId, ready: boolean) {
  const [list, setList] = useState<SubtitleListDto | null>(null);
  const [looking, setLooking] = useState(false);
  const [selected, setSelected] = useState<string | null>(null);
  const [state, setState] = useState<"loading" | "shown" | "failed">("loading");
  const chosen = useRef(false);
  const live = useRef(true);
  useEffect(() => { live.current = true; return () => { live.current = false; }; }, []);

  const look = useCallback(async (fetch: boolean) => {
    setLooking(true);
    try {
      const next = await client.getSubtitles(fileId, fetch);
      if (!live.current) return;
      setList(next);
      if (!chosen.current) setSelected(trackFor(next.tracks, savedLanguage())?.id ?? null);
    } catch { /* The video plays without them. */ } finally { if (live.current) setLooking(false); }
  }, [client, fileId]);
  useEffect(() => { if (ready) void look(false); }, [ready, look]);

  const select = useCallback((id: string | null) => {
    chosen.current = true;
    setSelected(id); setState("loading");
    const language = languageCode(list?.tracks.find(track => track.id === id)?.language ?? null);
    // A track without a language says nothing about the next video.
    if (id === null || language) saveLanguage(language);
  }, [list]);
  const track = list?.tracks.find(t => t.id === selected) ?? null;
  return { list, looking, selected, state, track, select, setState,
    open: () => { if (list?.inside === "fetch" && !looking) void look(true); } };
}
