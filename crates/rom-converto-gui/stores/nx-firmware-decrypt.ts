import { makeOpStore } from "./_makeOpStore";
import { useUiStore } from "~/stores/ui";

export const useNxFirmwareDecryptStore = makeOpStore("nx-firmware-decrypt", () => ({
  outputDir: "",
  keys: "",
  onConflict: useUiStore().defaultOnConflict,
  skipSpaceCheck: false,
  outputTemplate: "",
}));
