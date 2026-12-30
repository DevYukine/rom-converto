import { makeOpStore } from "./_makeOpStore";

export const usePs4VerifyStore = makeOpStore("ps4-verify", () => ({
  input: "",
}));
