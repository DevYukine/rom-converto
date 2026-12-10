# [0.28.0](https://github.com/DevYukine/rom-converto/compare/v0.27.0...v0.28.0) (2026-12-10)


### Bug Fixes

* **dol,rvl:** accept negative -l on compress and migrate ([d0169e1](https://github.com/DevYukine/rom-converto/commit/d0169e11d247a253323c13aed920fd2799c8119d))
* **gui:** move css.devSourcemap to dev.sourcemap.css ([77f7837](https://github.com/DevYukine/rom-converto/commit/77f7837f4d1ae3ec9659872f1cfb99b1802a94ec))


### Features

* add version, content type and id template tokens ([0f3439c](https://github.com/DevYukine/rom-converto/commit/0f3439c1ebcffdbd57efaf502f82b10cb8a422d7))
* **ctr:** accept cdn title archives in cdn-to-cia ([fa3bca1](https://github.com/DevYukine/rom-converto/commit/fa3bca1c513f88f08d7ec27a16e93d8231b1460b))
* **ctr:** decrypt encrypted roms before compressing with compress --decrypt in cli and gui ([f2e878c](https://github.com/DevYukine/rom-converto/commit/f2e878c1a70eb726cb99d7435fe4d33312333d17))
* fill title and id tokens for xbox, carts, chd and nup ([89f2d08](https://github.com/DevYukine/rom-converto/commit/89f2d0862dd641e560f797f51f5745857f217e2d))
* **gui:** make inspect values selectable ([075b6b0](https://github.com/DevYukine/rom-converto/commit/075b6b013019b147d59c8fb502022ca17360e9ad))
* **organize,ctr:** convert cdn dumps and bundle updates and dlc ([e2458ca](https://github.com/DevYukine/rom-converto/commit/e2458ca84e4aac6320cb9c4d507d4a650d362f6c))
* **organize:** add --no-compress ([4ad3ab5](https://github.com/DevYukine/rom-converto/commit/4ad3ab59c4b36767545fe04d17b944896efd773d))
* **organize:** add --no-decrypt ([6759832](https://github.com/DevYukine/rom-converto/commit/6759832a4e3607487cd3c57900b007bebf7e172d))
* **organize:** add --no-trim and --no-migrate ([3408cda](https://github.com/DevYukine/rom-converto/commit/3408cda405175995b495cf9822997315b0d732de))
* **organize:** copy cue and gdi sets with --no-compress ([c9d5ed0](https://github.com/DevYukine/rom-converto/commit/c9d5ed060ca1f70db09289dc63d13228fbd6444b))
* **organize:** name updates and dlc after their base game ([d42a924](https://github.com/DevYukine/rom-converto/commit/d42a92480da681a5d7487d8e2cd3adcea10bb0bb))
* **rvl:** convert cdn dumps to wad in cli, gui and organize ([de36e33](https://github.com/DevYukine/rom-converto/commit/de36e336dc0cc4c173d4e2117498acbfb55d5904))
* **wup:** convert cdn dumps to wua in cli, gui and organize ([be0fa43](https://github.com/DevYukine/rom-converto/commit/be0fa4354f2323fea5236c02c3412f9179c7f581))



# [0.27.0](https://github.com/DevYukine/rom-converto/compare/v0.26.0...v0.27.0) (2026-12-07)


### Bug Fixes

* **ctr:** stop warning that .bcxi bundles may not load now that azahar 2127.0 boots cxi mains ([8f7a6e9](https://github.com/DevYukine/rom-converto/commit/8f7a6e9f843e4447074b29dc7a477448e95bfdeb))
* **ntr:** decrypt and encrypt the Dragon Quest V and Prince of Persia carts mastered with a nonstandard secure-area id ([880e458](https://github.com/DevYukine/rom-converto/commit/880e4580a8ff6cb156eb53150f78c6a75c651393))
* **nx:** decrypt xci images whose hfs0 hash regions run past their headers ([fe2975c](https://github.com/DevYukine/rom-converto/commit/fe2975cbb934afa32a9db285f0c4259cd2f6c0e6))
* **wup:** read the app.xml title_version of loadiine titles as hex so wua folders and info carry the real version ([7b79ee4](https://github.com/DevYukine/rom-converto/commit/7b79ee48f789289728d225190f033e1788f2ef66))


### Features

* **patch:** apply xdelta3 patches with LZMA or DJW secondary compression, accept .xdelta3 and .xd3, and check their BLAKE3 digests ([117d923](https://github.com/DevYukine/rom-converto/commit/117d9232f42a44f5158c43ca9cce90a62e6fd8e4))



# [0.26.0](https://github.com/DevYukine/rom-converto/compare/v0.25.0...v0.26.0) (2026-12-04)


### Bug Fixes

* **ctr:** keep non-crypto ncch flags on decrypt and look up .3ds seeds by the big-endian title id ([c9beea6](https://github.com/DevYukine/rom-converto/commit/c9beea66da5535f4050b4890ebb281a0e3e86ef1))
* **info:** take a disc key passed with --keys again, with a deprecation warning ([99ba672](https://github.com/DevYukine/rom-converto/commit/99ba672dfd217fa5ec378e3adfe1ca264211b49d))
* **keys:** ignore a --keys file without keys for the console with a warning instead of failing ([4886c85](https://github.com/DevYukine/rom-converto/commit/4886c856d4dedbc213bc7a0771c59c19dcbeb3c6))
* **nx,nx2:** refuse to unpack over a folder that holds other archives ([bcfbfe5](https://github.com/DevYukine/rom-converto/commit/bcfbfe52249aa72b81315add600c05fe8a5302c6))
* **nx2:** verify zipped nx archives without prod.keys ([d90f40e](https://github.com/DevYukine/rom-converto/commit/d90f40effb7fccb02723df310cc7798c9ee6a4db))
* **nx:** check nx metadata and manifest size before compressing ([502ee90](https://github.com/DevYukine/rom-converto/commit/502ee90f79463677dc5a0a03858dcebdd3535cd3))
* **nx:** leave the xci update partition out of merges ([344e988](https://github.com/DevYukine/rom-converto/commit/344e9880ac79e9f0d9f116fe81b19d8dd63f4abc))
* **nx:** log which prod.keys file is loaded ([d52ef52](https://github.com/DevYukine/rom-converto/commit/d52ef5258b907b2aac1dc1e268a698615efb99d5))
* **nx:** pack nsp and xci files from a game folder's subfolders as containers ([ec1dcb4](https://github.com/DevYukine/rom-converto/commit/ec1dcb4e34e60d0350806370c499d544c469470b))
* **nx:** skip delta fragments an update lists but does not contain when merging ([9e003f6](https://github.com/DevYukine/rom-converto/commit/9e003f6e45d725557a42779f11560668563747f7))
* **ps3,chd:** compress a decrypted 3k3y image without --decrypt and check it with the disc's key first ([e1372ff](https://github.com/DevYukine/rom-converto/commit/e1372ff96f5dbc242d643a2e07df3a19f3ba8498))
* **ps3:** delete only the key file a decrypt read its key from with --delete-source ([8d9abc4](https://github.com/DevYukine/rom-converto/commit/8d9abc4dc6e480c4323c4d32f4950ffc689d05c1))
* **ps3:** refuse --skip-probe with --delete-source or with -R and --key, and take the one key of a --key file ([5dfad6b](https://github.com/DevYukine/rom-converto/commit/5dfad6b396ba14e1a60a8cb3d61ec57e607913d7))
* **wup:** keep a disc key with --delete-source while another disc in its folder still reads it ([c470918](https://github.com/DevYukine/rom-converto/commit/c470918a8941dcbd0699af829e56e522efe90a16))
* **wup:** keep a title folder that holds files the wua does not pack with --delete-source ([953e1df](https://github.com/DevYukine/rom-converto/commit/953e1df2a9921c138008b872d190797266081a19))


### Features

* **keys:** search key files beside the input, executable, cwd and config folder with --keys, --key and --seeddb overrides and one ps3_disc.keys list ([76adbbb](https://github.com/DevYukine/rom-converto/commit/76adbbb827de7986db241ec94a5b9df257b85a15))
* **ntr:** read the raw DS Blowfish table from nds_blowfish.bin as a key file ([9375706](https://github.com/DevYukine/rom-converto/commit/93757069e5373dd28692552e286a5266a16a6fbe))
* **nx,nx2:** pack switch and switch 2 games into nup and nx, convert between them, unpack to raw dumps and rebuild dnsp/dxci across lib, cli and gui ([86fe5f5](https://github.com/DevYukine/rom-converto/commit/86fe5f566c7b3287f3f3dfc646ba00bace91419c))
* **nx:** decrypt firmware dumps into an nxemu firmware dnsp and read firmware info across lib, cli and gui ([85de3e9](https://github.com/DevYukine/rom-converto/commit/85de3e9c40aa7fcd111eff976e5702a2f757966f))
* **nx:** extract romfs and exefs from base games, updates and dlc ([9a79460](https://github.com/DevYukine/rom-converto/commit/9a79460ee292874f0735a021a8d5f7d974886c17))
* **nx:** merge every game folder in one batch and write xci from nsp inputs ([2d641d7](https://github.com/DevYukine/rom-converto/commit/2d641d707c66b81d6c46ab91460c6ade9e1f8ff7))
* **organize:** write 7z, tar and tar.gz archives with --archive-format and repack inputs in another format ([4eba51e](https://github.com/DevYukine/rom-converto/commit/4eba51efe9cb6c383ed02e2d7251105400a0d786))
* **ps3,chd:** compress decrypted PS3 ISOs to DVD CHD for RPCS3 and decrypt encrypted ones with --decrypt ([385a22c](https://github.com/DevYukine/rom-converto/commit/385a22ceadf0e212809e6e41a1aa5ed048636db2))
* **psx:** write the eboot to a .pbp output file ([#46](https://github.com/DevYukine/rom-converto/issues/46)) ([040616b](https://github.com/DevYukine/rom-converto/commit/040616b5d56aad256e7916bd35d3cc6b1529308b))
* **runner,cli,gui:** delete sources after conversion with --delete-source ([9643bed](https://github.com/DevYukine/rom-converto/commit/9643bed319c887e22de7d24134349690cacc0faf))



# [0.25.0](https://github.com/DevYukine/rom-converto/compare/v0.24.0...v0.25.0) (2026-11-17)


### Bug Fixes

* **archive:** stop extracting a member on cancel and abort batch runs as cancelled ([0afccb5](https://github.com/DevYukine/rom-converto/commit/0afccb53ef6582bce1b07d395805de063dcb244d))
* **cli:** cancel on ctrl-break and console close on windows ([f08d807](https://github.com/DevYukine/rom-converto/commit/f08d80711c225d986f0704f554bfed0c2fb01949))
* **cli:** never self-update to a keyless build ([2decda2](https://github.com/DevYukine/rom-converto/commit/2decda24591d995377e6ff24188c5e9a2f6717b2))
* **clippy:** resolve needless_range_loop lints from rust 1.100 ([ebd424c](https://github.com/DevYukine/rom-converto/commit/ebd424cebe5c1dcb7837c4106abf01b9b60edb58))
* **cli:** run on an 8 MiB thread, cancel on SIGTERM and SIGHUP, accept BOM cue sheets ([8098151](https://github.com/DevYukine/rom-converto/commit/80981514466a237e0534f7e736a14e5978d952b3))
* **cue:** convert mode 2 images with form 2 sectors to iso, cso and zso ([b23c14d](https://github.com/DevYukine/rom-converto/commit/b23c14d03de503dc4cbb6e55cf20efd1b9d1d0ce))
* **dat:** rename onto fat32 and exfat and never overwrite a file while rolling back ([925636f](https://github.com/DevYukine/rom-converto/commit/925636f0d3a13965097b29c48dad3403a9968167))
* **gui:** keep the window maximized on windows ([dd7b324](https://github.com/DevYukine/rom-converto/commit/dd7b324978f25b39b2b27e9db9e3beb5d6603ee5))
* **psx:** remove an output folder a failed run created and replace an empty eboot ([86513d2](https://github.com/DevYukine/rom-converto/commit/86513d24a3b33081ecc947895ac70cf96cb7262f))
* **sega,nx:** accept a utf-8 bom in gdi sheets and keys files ([8adca2c](https://github.com/DevYukine/rom-converto/commit/8adca2c85bc9d9b54a7634f51a1f79aa6df0c25c))
* **sony:** read the serial from root-relative boot paths for psx titles ([#36](https://github.com/DevYukine/rom-converto/issues/36)) ([3ae3781](https://github.com/DevYukine/rom-converto/commit/3ae3781b8a40f511bdc8fef1004c721ff2187b63))


### Features

* **cli:** check self-update downloads against the release's SHA256SUMS ([0965d9b](https://github.com/DevYukine/rom-converto/commit/0965d9b02bfbf0670d818626a83e7df20d7f01e3))
* **dol,rvl:** convert disc images between iso, wbfs, gcz, wia and rvz in one step across lib, cli and gui ([b47bfe8](https://github.com/DevYukine/rom-converto/commit/b47bfe895a77b44cae8ea6c3fdbdc8783aa7fb9f))
* **lib:** add an embedded-keys feature to build without console keys ([#44](https://github.com/DevYukine/rom-converto/issues/44)) ([f109a4f](https://github.com/DevYukine/rom-converto/commit/f109a4f7a2cf95d904a5a74fa2de8d0536a66446))
* **patch:** add a standalone patch apply command across lib, cli and gui ([eb4a99d](https://github.com/DevYukine/rom-converto/commit/eb4a99d4a3a5122afb105a501109af16524263b0))
* **psx:** convert PS1 discs to PSP EBOOT.PBP files ([#37](https://github.com/DevYukine/rom-converto/issues/37)) ([f0c5912](https://github.com/DevYukine/rom-converto/commit/f0c5912ba38aa4dddbf9ab00ff7bced104d70736))



# [0.24.0](https://github.com/DevYukine/rom-converto/compare/v0.23.2...v0.24.0) (2026-10-11)


### Bug Fixes

* **archive:** cap the members an archive listing keeps ([34b2b37](https://github.com/DevYukine/rom-converto/commit/34b2b37ba8c0d1bc2dd6b2bcc2c4eda6f166857f))
* **archive:** extract tar and rar members by index ([2369156](https://github.com/DevYukine/rom-converto/commit/2369156f1c5e8543e92608752a67ac83b1a41040))
* **archive:** read a member that is not first in a solid 7z ([d32ac1e](https://github.com/DevYukine/rom-converto/commit/d32ac1e0a9845f1fc9c0b9164fa9138d9dbc9c4b))
* **archive:** refuse 7z archives whose decoder would need more than 1536 MiB ([3f82b1f](https://github.com/DevYukine/rom-converto/commit/3f82b1fd5a1a83dbe7c0815e069b40d70fd769a4))
* **archive:** report an unreadable archive in a recursive walk as skipped unless its name claims an image ([2829862](https://github.com/DevYukine/rom-converto/commit/28298621b263928acbb04e25554caa0767b60215))
* **archive:** skip an archive whose member also sits unpacked beside or under it ([99c3961](https://github.com/DevYukine/rom-converto/commit/99c396169c36dfe985aa2db789ffe7932ab44e72))
* **archive:** stop staging a member past its declared size ([916f70c](https://github.com/DevYukine/rom-converto/commit/916f70c4d3fa14067faa6e63def15da3daff01e0))
* **chd:** exit non-zero when a recursive verify or in-place migrate fails a file ([4dd7cdf](https://github.com/DevYukine/rom-converto/commit/4dd7cdfc9ebe55aaeb309f26d62cd886a3ba950d))
* **chd:** honor gd-rom pad frames when extracting, hashing and inspecting chds ([dc4020d](https://github.com/DevYukine/rom-converto/commit/dc4020d7b8f344cdfb89abbae8c6206c374899b9))
* **chd:** validate unit size and reject oversubscribed map trees ([f3b3c0c](https://github.com/DevYukine/rom-converto/commit/f3b3c0cad65394db7c2820125c65ddf57b4166a1))
* **ctr:** copy twl content with the full 64-bit size ([2a7fdeb](https://github.com/DevYukine/rom-converto/commit/2a7fdeba5b9cadf4a50c9d2dc666ec7efea59803))
* **ctr:** flag title-key encrypted cias and boot a cxi only from a bcxi in bundle info ([df9199a](https://github.com/DevYukine/rom-converto/commit/df9199aa524a852dc30a13ac68b6eb7e6272deef))
* **ctr:** stage in-place rewrites under a temp name and accept read-only inputs ([69bee99](https://github.com/DevYukine/rom-converto/commit/69bee990526452afaa4ca99d6e4814987c0197fa))
* **ctr:** validate tmd content info ranges before rebuilding hashes ([f205046](https://github.com/DevYukine/rom-converto/commit/f205046ea5290ff75f79f062c3584d57e1867d11))
* **cue:** write the extracted iso through a scratch file and honor cancel ([30a08fa](https://github.com/DevYukine/rom-converto/commit/30a08fa4d1e20b68e49abe2662c9acbef008c721))
* **gui:** accept iso on the psp and ps2 convert page and compress it to chd ([fe8ae77](https://github.com/DevYukine/rom-converto/commit/fe8ae776ea67796947bf4cb6cc85dc36dabc5e2e))
* **gui:** carry the output directory into templated jobs ([3fbabdf](https://github.com/DevYukine/rom-converto/commit/3fbabdf7ea3a99da738a67a472f7d4d18aa9ba7e))
* **gui:** drop per-member output hints on the bundle page ([3e1dca1](https://github.com/DevYukine/rom-converto/commit/3e1dca11e001a2dbac2535f59f1d62fac7d791a6))
* **gui:** echo every staged input on the merge and bundle pages ([d49c591](https://github.com/DevYukine/rom-converto/commit/d49c591a6b168f0a3bc5739b3037090ef3571088))
* **gui:** echo the conflict policy the job sends ([c31369c](https://github.com/DevYukine/rom-converto/commit/c31369c97918644dbedf61d7c806b5c9fc46731b))
* **gui:** keep modal text in the theme color ([a8d0c72](https://github.com/DevYukine/rom-converto/commit/a8d0c72540cb26769c5b6f6eb1971d744d792be9))
* **gui:** keep preset list fields editable while typing ([8ad5429](https://github.com/DevYukine/rom-converto/commit/8ad5429aeb80c4925074780d15e4eb9f570296ad))
* **gui:** keep truncated paths reading left to right ([94ce606](https://github.com/DevYukine/rom-converto/commit/94ce606f223fc751fc6d26e434add5f66761a1f6))
* **gui:** let the runner name archive outputs on the ctr, ntr and nx pages ([128c25c](https://github.com/DevYukine/rom-converto/commit/128c25c07f05b598c5610d846c9c37d7fbc1fb06))
* **gui:** let the runner name nxemu outputs of archived and templated inputs ([108dd12](https://github.com/DevYukine/rom-converto/commit/108dd126d3ad464f8313555e8e9b9e631e00ae36))
* **gui:** show the real default folder on the nx split and ctr unbundle pages ([7b301f0](https://github.com/DevYukine/rom-converto/commit/7b301f0e37f33796ef2b3c2a4f072380e27596e3))
* **gui:** stop offering rename on directory output pages ([8d0f570](https://github.com/DevYukine/rom-converto/commit/8d0f5703baad1b945d24c7b78206924b61cd130b))
* **nx:** bound pfs0 and hfs0 name offsets and decoded name size ([66846e2](https://github.com/DevYukine/rom-converto/commit/66846e24a205051f64bcc7b45790bb6e88a4fa00))
* **nx:** cap and deduplicate xci root partitions when walking containers ([0534f22](https://github.com/DevYukine/rom-converto/commit/0534f22a6d0f582863e485a2b360355be719b534))
* **nx:** hash rewritten nca prefixes in chunks and refuse entries past the end of the file when decrypting ([7cfb46f](https://github.com/DevYukine/rom-converto/commit/7cfb46f90b47d16ed743064b47ba3244c7e13b57))
* **nx:** reject overflowing romfs extents and cyclic hash chains ([4b2a99e](https://github.com/DevYukine/rom-converto/commit/4b2a99e78933e9b0b532a85b618da5ec412470ba))
* **nx:** stage split outputs and publish them together ([8805ba4](https://github.com/DevYukine/rom-converto/commit/8805ba48d5486f99d18ece0c73eee1a528e74480))
* **nx:** strip compound suffixes without splitting utf-8 names ([7ee7146](https://github.com/DevYukine/rom-converto/commit/7ee7146d97367c7034fc68db946c0b6d98d54223))
* **organize:** anchor clean deletions and backups to directory handles ([66ee418](https://github.com/DevYukine/rom-converto/commit/66ee418a4ceec8a267f7e50fd8afbe1423003e00))
* **organize:** use a plain rename for backups on platforms without no-replace rename ([ec10217](https://github.com/DevYukine/rom-converto/commit/ec102170587410ea82ac42dba500d1de44aba133))
* **psp:** write the extracted iso through a scratch file and honor cancel ([5eac564](https://github.com/DevYukine/rom-converto/commit/5eac5641a38b4209b0573f33f4853f6d38817cd6))
* **runner:** let overwrite reruns regenerate walked outputs once their source was read ([0ebe48b](https://github.com/DevYukine/rom-converto/commit/0ebe48b5f3ff65c0d61b84e089f5cd21438c07eb))
* **runner:** refuse a directory output path inside a directory input ([d6a0102](https://github.com/DevYukine/rom-converto/commit/d6a01026f6513612c7bd59a068340bfb17015129))
* **runner:** refuse a directory output that is its own input instead of deleting it ([3a2cd5a](https://github.com/DevYukine/rom-converto/commit/3a2cd5a0eb3ffbbdfa4d3363b938291dbdb74b56))
* **runner:** run hash and fixdat writes on the blocking pool ([7f181db](https://github.com/DevYukine/rom-converto/commit/7f181db9f19b185497239d5f6f7a231479657fe4))
* **rvl:** bound u8 directory ends and listed path size ([3e10514](https://github.com/DevYukine/rom-converto/commit/3e105146a63e42373bdf05d1f5ac6d6695f8ad73))
* **rvl:** clamp banner texture coordinates before sampling ([f63c521](https://github.com/DevYukine/rom-converto/commit/f63c5210265a12a25749612d76e594eb90d89976))
* **util:** keep a panicked worker pool from hanging its readers ([8394481](https://github.com/DevYukine/rom-converto/commit/839448196e1b91a65be6a6e07f733599410eac54))
* **util:** write scratch outputs through the reserved file handle ([91dad2a](https://github.com/DevYukine/rom-converto/commit/91dad2abc98414a7f249a55a72c4d1d8d8e84c24))
* **vita:** reject invalid utf-8 and duplicate pkg item paths ([4133824](https://github.com/DevYukine/rom-converto/commit/413382436d8b4a9162ccfb3e92b0fee782d14bde))
* **wup:** cap decoded wua block size on the multi-frame path ([0ff93ac](https://github.com/DevYukine/rom-converto/commit/0ff93aca6974775154bf25ca0a251edb5a3dd874))
* **wup:** read the company code prefix on a char boundary ([2e51991](https://github.com/DevYukine/rom-converto/commit/2e519917437cf6bf7c5232e53a06f4e9119e4587))
* **xbox:** cap directory nesting depth ([5bb90a9](https://github.com/DevYukine/rom-converto/commit/5bb90a955a88039583238959ea4277747b874dbd))
* **xenon:** refuse symlinked folders in the games on demand output tree ([a175704](https://github.com/DevYukine/rom-converto/commit/a175704e3a5444faacd4b749f8163fe427c8e153))
* **zar:** reject case-insensitive duplicate entries when writing ([4c17fe5](https://github.com/DevYukine/rom-converto/commit/4c17fe5269882eb5c0ad5d0bc3b7d89e471809a8))
* **zar:** reject invalid utf-8 entry names and duplicate extraction paths ([9935929](https://github.com/DevYukine/rom-converto/commit/993592923e215f4385fa8d4d4ac679a213040968))


### Features

* **chd:** compress dreamcast gdi sets into gd-rom chds across lib, cli and gui ([cedb26b](https://github.com/DevYukine/rom-converto/commit/cedb26b7104614033312594d159a83af27bf3b67))
* **ctr:** bundle and unbundle Azahar .bcia/.bcci/.bcxi roms and inspect bundled titles across lib, cli and gui ([33dcce4](https://github.com/DevYukine/rom-converto/commit/33dcce476a0824cca25e946859e5e99d4a5d4a0a))
* **gui:** polish layouts, pickers and result views across every page and window size ([519125a](https://github.com/DevYukine/rom-converto/commit/519125a94cbfe82489ddb137fdcbb255f97d4d69))
* **nx:** decrypt nsp and xci into nxemu dnsp and dxci across lib, cli and gui ([4c26447](https://github.com/DevYukine/rom-converto/commit/4c264475a8098bd44c3a333a1dd31db188d99dba))
* open archives in recursive batch runs and add -R to nx split and xenon convert ([d4fdc75](https://github.com/DevYukine/rom-converto/commit/d4fdc75c750ec3c461277f07ef18b65093cda6b9))
* **organize:** place multi-disc sets in per-game folders with --multi-disc-dirs ([25411a6](https://github.com/DevYukine/rom-converto/commit/25411a63a6a8ec1a7a16ac64888ab7a2e3a9b786))



