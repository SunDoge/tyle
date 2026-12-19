import { rust } from "anvix/rust";
import { commandTest } from "anvix/core";

rust.binary({ name: "tyle", package: "tyle-cli", bin: "tyle", locked: true });
commandTest({
  name: "tests",
  tool: "cargo",
  args: ["test", "--locked", "--workspace", "--all-features"],
});
