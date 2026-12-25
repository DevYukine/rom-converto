import { chd } from "./chd";
import { cso } from "./cso";
import { ctr } from "./ctr";
import { disc } from "./disc";
import { dol } from "./dol";
import { god } from "./god";
import { laserDisc } from "./laser-disc";
import { ntr } from "./ntr";
import { nup } from "./nup";
import { nx } from "./nx";
import { nxFirmware } from "./nx-firmware";
import { nxRaw } from "./nx-raw";
import { nxar } from "./nxar";
import { pbp } from "./pbp";
import { pkg } from "./pkg";
import { playlist } from "./playlist";
import { ps3 } from "./ps3";
import { ps4Pkg } from "./ps4-pkg";
import { ps5Pkg } from "./ps5-pkg";
import { psp } from "./psp";
import { psx } from "./psx";
import { retro } from "./retro";
import { rvl } from "./rvl";
import { vpk } from "./vpk";
import { wad } from "./wad";
import { wup } from "./wup";
import { x1z } from "./x1z";
import { xbox } from "./xbox";
import { xboxFolder } from "./xbox-folder";
import { xenon } from "./xenon";
import type { InfoKind, KindModule } from "./types";

// One entry per InfoResult kind. A kind left out is a type error, so adding a
// console is adding a module here and nowhere else.
export const kindModules: { [K in InfoKind]: KindModule<K> } = {
	chd,
	cso,
	ctr,
	dol,
	rvl,
	wad,
	wup,
	nx,
	nx_firmware: nxFirmware,
	nup,
	nxar,
	nx_raw: nxRaw,
	xbox,
	xenon,
	x1z,
	xbox_folder: xboxFolder,
	god,
	ps3,
	ps4_pkg: ps4Pkg,
	ps5_pkg: ps5Pkg,
	psx,
	psp,
	laser_disc: laserDisc,
	ntr,
	retro,
	pbp,
	vpk,
	pkg,
	disc,
	playlist,
};
