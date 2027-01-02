import { makeOpStore } from "./_makeOpStore";

export const usePs5VerifyStore = makeOpStore("ps5-verify", () => ({
  input: "",
}));
