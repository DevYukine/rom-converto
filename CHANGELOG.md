# [0.29.0](https://github.com/DevYukine/rom-converto/compare/v0.28.0...v0.29.0) (2026-12-29)


### Bug Fixes

* **chd:** show LaserDisc duration and frame rate like the AVI ([bd1202b](https://github.com/DevYukine/rom-converto/commit/bd1202b14338925734305f98335e09e04e6a13f3))
* **chd:** write Redump Dreamcast cues as GD-ROM CHDs ([c20cdbc](https://github.com/DevYukine/rom-converto/commit/c20cdbc9fbb863a7fb4005d87203d2478c056dc8))
* **ctr:** read SMDH from ExeFS when a CIA has no meta ([916ce85](https://github.com/DevYukine/rom-converto/commit/916ce85a994de073688a54571d89ba10ede5e0d5))
* **ctr:** read SMDH of seed-crypto titles ([b4beec1](https://github.com/DevYukine/rom-converto/commit/b4beec13d4fb858890671b2503accee6e328c4f6))
* **ctr:** show ticket and TMD of CIAs that cannot be decrypted ([faef60d](https://github.com/DevYukine/rom-converto/commit/faef60d14875824bbadcbc9b6b8c8b98022749a7))
* **dol,rvl:** bound memory when listing files of a crafted disc ([9771e3d](https://github.com/DevYukine/rom-converto/commit/9771e3d5b4f674a9fcfd31c3b440dbb9e6628395))
* **gui:** move switch romfs/exefs extraction under extract ([243e160](https://github.com/DevYukine/rom-converto/commit/243e160a67da63f7feb218f697339281ec3329e1))
* **gui:** offer inspect actions only for accepted inputs ([3c17f17](https://github.com/DevYukine/rom-converto/commit/3c17f17012aa8bd53e7690d329fd091367b12564))
* **info:** read headerless NES, Atari 7800 and Lynx ROMs ([b2d6385](https://github.com/DevYukine/rom-converto/commit/b2d6385d0951d79b4a7cfeb53afad5fd416d8cfc))
* **nx,nx2:** read firmware through nx info and nx2 info ([a5e72dc](https://github.com/DevYukine/rom-converto/commit/a5e72dc1199aeeb1d71ba60df7f4cdef92e0669f))
* **nx:** decrypt update sections with an empty AesCtrEx table ([f853665](https://github.com/DevYukine/rom-converto/commit/f853665f3cae6a856709e75064b5f7eba347a983))
* **nx:** detect firmware folders with nested NCAs ([2b6ca21](https://github.com/DevYukine/rom-converto/commit/2b6ca2125ea5fd48a64cd13f1c7614cac36ae068))
* **nx:** read decrypted NSP and XCI without prod.keys ([f98925f](https://github.com/DevYukine/rom-converto/commit/f98925fcac3ae246f64d6c26d4e402144fa6c9ab))
* **organize:** keep one region of games without a clone link ([14d3169](https://github.com/DevYukine/rom-converto/commit/14d316965206ea506783d148347da3526a4768ce))
* **organize:** link archives already in the target format ([3ef760b](https://github.com/DevYukine/rom-converto/commit/3ef760ba3f2ece197af930acd9c8c0a8da814fc5))
* **organize:** restore trimmed ROMs by footer or chip size ([541b6da](https://github.com/DevYukine/rom-converto/commit/541b6da91fd667654e6ab636144384d55fdec2e7))
* **ps3:** print PS3 CHD content like a PS3 ISO ([79aac01](https://github.com/DevYukine/rom-converto/commit/79aac01fa7df256721d0c9494682e417208c4b3c))
* **psx:** say why discs can't share one EBOOT, naming the missing multi-disc key ([#63](https://github.com/DevYukine/rom-converto/issues/63)) ([b23beba](https://github.com/DevYukine/rom-converto/commit/b23beba1ee3d8df333d4a7be19f07f734e0fdddd))
* **runner:** leave skipped and failed files out of size totals ([122f1ca](https://github.com/DevYukine/rom-converto/commit/122f1ca2effbdcd57bc766ff7d444c524de0c023))
* **rvl:** keep WBFS small when a listed partition is blank ([1bf70ae](https://github.com/DevYukine/rom-converto/commit/1bf70ae9a68362b2cc5e5895d94fd4c31dcd9005))
* **wup:** read app.xml from NUS titles ([94dd9d5](https://github.com/DevYukine/rom-converto/commit/94dd9d5a4c39766ecf08b162edf0fe4d9187b661))
* **wup:** read update and DLC titles in WUA ([61f8bfe](https://github.com/DevYukine/rom-converto/commit/61f8bfef7e6af78640aa3996ffacb12e1459c227))
* **wup:** reject TMD folders of other consoles ([8123d41](https://github.com/DevYukine/rom-converto/commit/8123d419a0b5fa658f5aa9724f873021f154c819))
* **xbox:** read 360 ISOs at every disc base ([84d90b5](https://github.com/DevYukine/rom-converto/commit/84d90b552e3ee456136353cbb46fb9019736b0c9))


### Features

* **archive:** stage archived CDN titles for info ([645e7e6](https://github.com/DevYukine/rom-converto/commit/645e7e6db6f800f417f22e245e55f73d5f4d746e))
* **chd,cso:** read Saturn, Sega CD and Dreamcast headers ([2d6943c](https://github.com/DevYukine/rom-converto/commit/2d6943cc2a4a80808f419f0054f86abce4056d6b))
* **chd:** name the media and list GD-ROM track positions ([1d5a67b](https://github.com/DevYukine/rom-converto/commit/1d5a67b380afc8281881627a09922024f30589f2))
* **cli,gui:** support --output-template on every writing command ([38eecc4](https://github.com/DevYukine/rom-converto/commit/38eecc40b062bcfb8994d4908e80e5ef8f19d2c3))
* **cli,gui:** trim and untrim GBA and DS ROMs ([ae2aa14](https://github.com/DevYukine/rom-converto/commit/ae2aa144e33afe7f2c3f1bea8e4497076263dfec))
* **cli:** route self-update through the installing package manager ([41a1f5e](https://github.com/DevYukine/rom-converto/commit/41a1f5e0a5a32313ebb76c6fcf247b4cbd455603))
* **ctr:** read 3DS CDN folders ([be07d02](https://github.com/DevYukine/rom-converto/commit/be07d024df2f644889ef6f4631ed52a025a480a5))
* **ctr:** show full details for every bundle member ([d430f22](https://github.com/DevYukine/rom-converto/commit/d430f2206e498b8fd6865c5967976c1842f5529b))
* **ctr:** show Z3DS container details ([07c82fe](https://github.com/DevYukine/rom-converto/commit/07c82fe7b7157e40082ac50d23295846ef380081))
* **dol,rvl:** show RVZ, WIA, GCZ, WBFS and NKit details ([f47e1af](https://github.com/DevYukine/rom-converto/commit/f47e1af4c6580727fecdfe8ed7bec0781aadef78))
* **gui:** show the package manager update command for managed installs ([c774ae2](https://github.com/DevYukine/rom-converto/commit/c774ae29bf8838bb7d1e8049f61401d79107c7cb))
* **info:** add a normalized display block to info JSON ([f5dd60f](https://github.com/DevYukine/rom-converto/commit/f5dd60f2584c0228f21e3ac98842b2766d9aa78f))
* **info:** encode embedded PNGs as base64 strings in JSON ([073c645](https://github.com/DevYukine/rom-converto/commit/073c645541640e0e9a5939a1a6f0881c53b3219c))
* **info:** include title folders and firmware zips in --batch ([384bb68](https://github.com/DevYukine/rom-converto/commit/384bb6881317c4cef66db0def659796928780256))
* **info:** name the archive member info read ([72155f4](https://github.com/DevYukine/rom-converto/commit/72155f4c3eaa9e340820961d52e977f42793a10a))
* **info:** read cue sheets and ISOs of any CD system ([8c0c247](https://github.com/DevYukine/rom-converto/commit/8c0c247a2d347c359e831b0642df4f3681281b2e))
* **info:** read EBOOT, PSP and Vita extract folders ([1c2a993](https://github.com/DevYukine/rom-converto/commit/1c2a993e0bec731cd58a87dae0901891d63b755c))
* **info:** read m3u playlists ([229dda9](https://github.com/DevYukine/rom-converto/commit/229dda901ae4477e13e049caa326e890ad97a30b))
* **info:** read SNES extended headers and GBA save types ([dcc8a14](https://github.com/DevYukine/rom-converto/commit/dcc8a14ec5c682ebe1b1de81acb8a764419da91e))
* **info:** save PSP and PS3 icons from CHD and CSO with --save-icon ([79056fe](https://github.com/DevYukine/rom-converto/commit/79056fe89d0e6e103239afba005a7c061ec9dd4d))
* **ntr:** read the DSi header and DSiWare banners ([b70d6e4](https://github.com/DevYukine/rom-converto/commit/b70d6e4f963d75bb1816f6244a32b11583df6636))
* **nx,nx2:** read RAW dump folders ([85f7214](https://github.com/DevYukine/rom-converto/commit/85f721402a1c6d5edf710a6e804a6151fec9e58c))
* **nx,nx2:** show localized titles and NACP for NUP and NX ([95dcd49](https://github.com/DevYukine/rom-converto/commit/95dcd4922ddfac19572ef6efaa15e18da517c66d))
* **nx:** name every title of a merged NSP or XCI ([ed9ac41](https://github.com/DevYukine/rom-converto/commit/ed9ac412671646fcced166e6dac6391bd8ee35db))
* **nx:** read the XCI gamecard header ([209cdc7](https://github.com/DevYukine/rom-converto/commit/209cdc73318ba5ee71d00b68bf651b0ee1c3e365))
* **nx:** show NCZ compression details ([6ef4fdc](https://github.com/DevYukine/rom-converto/commit/6ef4fdc109cbc1fa2915f20d01fd463f2cef7c60))
* **ps3:** make ps3 info --json print the standard info object ([415943e](https://github.com/DevYukine/rom-converto/commit/415943ef6979046e0d597e198e7661d3cfed7b77))
* **psp,ps3,wup:** read PIC1 and bootTvTex backgrounds in info ([9a7d231](https://github.com/DevYukine/rom-converto/commit/9a7d2312cc75fdd677ac162f2db702c41d45cb95))
* **psx:** list every disc of a PS1 EBOOT ([8f218dc](https://github.com/DevYukine/rom-converto/commit/8f218dce7b7f7022bcdc99ba91fd16c6bbb0b30c))
* **psx:** show the region of PS1 and PS2 discs ([b86eca4](https://github.com/DevYukine/rom-converto/commit/b86eca46bf689878879462a92ed428ab5fc05209))
* **rvl:** accept split WBFS parts and count every part ([7c05f27](https://github.com/DevYukine/rom-converto/commit/7c05f2762b129cf308eed28f64dfe7581171e18b))
* **rvl:** read WAD files and Wii CDN folders ([a612a11](https://github.com/DevYukine/rom-converto/commit/a612a11af922bb4fe7cb2e16a320f637479cc180))
* **rvl:** remove update and channel partitions on convert ([0db8005](https://github.com/DevYukine/rom-converto/commit/0db8005b954ce961d14cdce2223c4866a5cff071))
* **template:** add {latestVersion} and {contentCounts} tokens ([d304ad9](https://github.com/DevYukine/rom-converto/commit/d304ad9b52889d1fa17a446dfc61cee9466b3c57))
* **vita,psp,ps3:** show versions of PSN packages ([beda25e](https://github.com/DevYukine/rom-converto/commit/beda25ee3bfe8501711a7ec99cc39d2865d9ff1b))
* **wup:** show WUX container details ([94a4fbd](https://github.com/DevYukine/rom-converto/commit/94a4fbdc8103f34fc3d6f74178098819bbc840c1))
* **xbox,xenon:** read extracted game folders ([39be7d6](https://github.com/DevYukine/rom-converto/commit/39be7d66c049b42dc19eda5de1872062e638336b))
* **xenon:** read Games on Demand trees ([0e04ff4](https://github.com/DevYukine/rom-converto/commit/0e04ff4c3e0d528ff11b621cc43308d9f9e920be))
* **xenon:** show XBE metadata for Xbox games in ZAR ([565a487](https://github.com/DevYukine/rom-converto/commit/565a48786cd47e044568a90341a4faa8ede468f9))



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



