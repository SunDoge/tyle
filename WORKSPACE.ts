import { workspace } from "anvix/workspace";
import { bun } from "anvix/bun";
import { system } from "anvix/system";

workspace({ name: "tyle", members: ["website"] });
bun.toolchain({ version: "1.4.5", provider: system() });
