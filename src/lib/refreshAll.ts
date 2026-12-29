import { useGalleryStore } from "@/features/gallery/galleryStore";
import { useCharactersStore } from "@/features/characters/charactersStore";
import { useDuplicatesStore } from "@/features/duplicates/duplicatesStore";
import { useTrashStore } from "@/features/trash/trashStore";
import { useAiStore } from "@/features/ai/aiStore";
import { useOrganizeStore } from "@/features/ai/organizeStore";
import { useImportStore } from "@/features/import/importStore";
import { useUiStore } from "@/stores/ui";

/**
 * Reload the main data stores after an out-of-band operation (history undo /
 * redo / keyboard shortcut) that may touch any module's data. Also refreshes
 * an open character detail, the AI views (computed results and organizing
 * progress are reconciled against current state on the backend), and the
 * import card/preview.
 */
export function refreshAll() {
  void useGalleryStore.getState().load();
  const characters = useCharactersStore.getState();
  void characters.load();
  if (characters.detailName) void characters.openDetail(characters.detailName);
  void useDuplicatesStore.getState().load();
  void useTrashStore.getState().load();
  void useAiStore.getState().load();
  void useOrganizeStore.getState().load();
  void useImportStore.getState().reloadAfterHistory();
  useUiStore.getState().bumpDataVersion();
}
