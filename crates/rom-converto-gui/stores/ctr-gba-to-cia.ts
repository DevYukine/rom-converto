import { makeOpStore } from "./_makeOpStore";
import { useUiStore } from "~/stores/ui";

export const useCtrGbaToCiaStore = makeOpStore("ctr-gba-to-cia", () => ({
  input: "",
  outputDir: "",
  onConflict: useUiStore().defaultOnConflict,
  skipSpaceCheck: false,
  outputTemplate: "",
  reportFile: "",
  verifyAfter: false,
  saveType: "",
  rtc: "auto",
  title: "",
  titleId: "",
  icon: "",
  banner: "",
  recursive: true,
  maxDepth: null as number | null,
}));
