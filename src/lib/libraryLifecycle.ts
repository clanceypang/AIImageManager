import { useCharactersStore } from "@/features/characters/charactersStore";
import { useCoverFramingStore } from "@/features/characters/coverFramingStore";
import { useCoverHeadStore } from "@/features/characters/coverHeadStore";
import { useScreeningStore } from "@/features/characters/screeningStore";
import { useFavoritesHallStore } from "@/features/favorites/favoritesHallStore";
import { useDuplicatesStore } from "@/features/duplicates/duplicatesStore";
import { useTrashStore } from "@/features/trash/trashStore";
import { useAiStore } from "@/features/ai/aiStore";
import { useOrganizeStore } from "@/features/ai/organizeStore";
import { useImportStore } from "@/features/import/importStore";
import { clearPreviewPrefetchCache } from "@/lib/detailPreviewIpc";
import { useUiStore } from "@/stores/ui";

/**
 * Called only after the backend confirmed a library switch (scan committed and
 * the active root changed). Clears selections, predictions and pending UI
 * state so nothing from the previous library stays actionable; each store
 * bumps its own request sequence so late responses are discarded.
 *
 * A failed switch never calls this — the previous library context is kept.
 */
export function onLibrarySwitched() {
  useCharactersStore.getState().reset();
  useCoverFramingStore.getState().reset();
  useCoverHeadStore.getState().reset();
  useScreeningStore.getState().close();
  useFavoritesHallStore.getState().reset();
  useDuplicatesStore.getState().reset();
  useTrashStore.getState().reset();
  useAiStore.getState().reset();
  useOrganizeStore.getState().reset();
  useImportStore.getState().reset();
  clearPreviewPrefetchCache();
  const ui = useUiStore.getState();
  ui.setJob(null);
  ui.bumpDataVersion();
}
