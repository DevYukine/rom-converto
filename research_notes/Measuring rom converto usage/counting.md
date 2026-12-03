# Installed base and first use

## Fedora DNF Count Me

### Takeaway

Fedora estimates weekly active systems from repository metadata requests. The client adds an age bucket and keeps its weekly state locally. [Fedora infrastructure documentation](https://github.com/fedora-infra/mirrors-countme/blob/185921b6d51aecc1e29429ed31106638551e5224/README.md#L10-L22)

### Cited Findings

- DNF5 5.4.8.0 adds `countme=N` to an eligible normal metalink or mirrorlist request. Counting requires the repository option to be enabled, a remote handle and root privileges. DNF defaults to off. Fedora's official repositories enable it. [DNF5 configuration](https://dnf5.readthedocs.io/en/latest/dnf5.conf.5.html#countme-options-label) [DNF5 source](https://github.com/rpm-software-management/dnf5/blob/5.4.8.0/libdnf5/repo/repo_downloader.cpp#L768-L795) [Fedora configuration](https://github.com/fedora-infra/mirrors-countme/blob/185921b6d51aecc1e29429ed31106638551e5224/README.md#L48-L71)
- Seven-day windows start Monday at midnight UTC. A per-repository local `countme` file stores its format version, epoch, last counted window and remaining request budget. The client picks a uniformly random budget of 1–4, decrements it on each eligible attempt and marks the request when it reaches zero. It then updates the cookie before the network result is known. [DNF5 metadata setup](https://github.com/rpm-software-management/dnf5/blob/5.4.8.0/libdnf5/repo/repo_downloader.cpp#L253-L267) [DNF5 constants and state](https://github.com/rpm-software-management/dnf5/blob/5.4.8.0/libdnf5/repo/repo_downloader.cpp#L732-L861)
- Buckets 1–4 cover age steps 0–1, 2–4, 5–24 and 25+ weeks from the start of the installation week. DNF reads the modification time of `/etc/machine-id` locally, falling back to the first flagged week if the file is absent, empty or uninitialized. The HTTP query contains the bucket rather than the ID, and Fedora's count pipeline uses timestamp, repo, architecture and User-Agent. It accepts HTTP 200 or 302. [DNF5 source](https://github.com/rpm-software-management/dnf5/blob/5.4.8.0/libdnf5/repo/repo_downloader.cpp#L829-L886) [Fedora input fields](https://github.com/fedora-infra/mirrors-countme/blob/185921b6d51aecc1e29429ed31106638551e5224/README.md#L101-L116) [Fedora bucket steps](https://github.com/fedora-infra/mirrors-countme/blob/185921b6d51aecc1e29429ed31106638551e5224/README.md#L172-L181)

### Inferences

- From a fresh budget, one eligible attempt has a 25% chance of carrying the flag. Sparse use, a failed flagged request, and clients that never reach a counting repository reduce coverage. Counting has repository granularity, so summing unrelated repo counts can count the same installation multiple times. Fedora also documents systemic timing bias in daily counts. [DNF5 selection and write](https://github.com/rpm-software-management/dnf5/blob/5.4.8.0/libdnf5/repo/repo_downloader.cpp#L793-L861) [Fedora timing](https://github.com/fedora-infra/mirrors-countme/blob/185921b6d51aecc1e29429ed31106638551e5224/README.md#L73-L96)
- A weekly marker can count a sporadically opened GUI without a stable identifier. A random ordinal of 1–4 would miss many users who open it only once a week. With no stable ID, weekly totals also cannot be combined into deduplicated monthly totals or linked to first use.

### Gaps

- No calibration found for how these coverage effects would translate from automated repository traffic to a GUI opened manually.

## Syncthing usage reporting

### Takeaway

Syncthing asks permission, previews the payload and sends the same random report ID from a configuration on every scheduled report. Its server counts the latest active reports keyed by that ID. [Consent UI](https://github.com/syncthing/syncthing/blob/v2.1.7/gui/default/syncthing/usagereport/usageReportModalView.html#L1-L24) [Server report storage](https://github.com/syncthing/syncthing/blob/v2.1.7/cmd/infra/ursrv/serve/serve.go#L374-L392)

### Cited Findings

- The default `urAccepted=0` is undecided, `-1` is declined and a positive value is the reporting version accepted. The client generates `urUniqueID` only when `URAccepted > 0` and the configuration field is empty, using `rand.String(8)`, eight cryptographically random characters. The persisted XML field is `urUniqueID`, its configuration JSON field is `urUniqueId` and the report JSON field is `uniqueID`. [Configuration docs](https://docs.syncthing.net/users/config.html#config-option-options.uraccepted) [Config fields](https://github.com/syncthing/syncthing/blob/v2.1.7/lib/config/optionsconfiguration.go#L39-L43) [ID generation](https://github.com/syncthing/syncthing/blob/v2.1.7/lib/config/optionsconfiguration.go#L139-L145) [Randomness](https://github.com/syncthing/syncthing/blob/v2.1.7/lib/rand/random.go#L25-L48) [Report field](https://github.com/syncthing/syncthing/blob/v2.1.7/lib/ur/contract/contract.go#L19-L27)
- The service sends the persisted ID with a JSON POST once the configured startup delay expires (default 1800 seconds), then every 24 hours while running, for `URAccepted >= 2`. A change to the accepted version, ID or endpoint resets the timer immediately. [Report construction](https://github.com/syncthing/syncthing/blob/v2.1.7/lib/ur/usage_report.go#L101-L117) [Posting and scheduling](https://github.com/syncthing/syncthing/blob/v2.1.7/lib/ur/usage_report.go#L349-L406) [Delay default](https://github.com/syncthing/syncthing/blob/v2.1.7/lib/config/optionsconfiguration.go#L39-L43)
- The server stores the latest report by `UniqueID`. Its metrics collector removes reports older than 24 hours. It also derives a network address from the proxy or remote connection and can use it for country lookup. [Latest report](https://github.com/syncthing/syncthing/blob/v2.1.7/cmd/infra/ursrv/serve/serve.go#L374-L392) [Cutoff value](https://github.com/syncthing/syncthing/blob/v2.1.7/cmd/infra/ursrv/serve/prometheus.go#L39-L46) [Expiry logic](https://github.com/syncthing/syncthing/blob/v2.1.7/cmd/infra/ursrv/serve/prometheus.go#L151-L164) [Server address handling](https://github.com/syncthing/syncthing/blob/v2.1.7/cmd/infra/ursrv/serve/serve.go#L286-L342)

### Inferences

- A rolling distinct count measures reporting configurations. A user can have several configurations, a copied configuration can reuse an ID and a reset can generate a fresh one. A random stable ID supports deduplication and enables linking reports across periods. A first report could be recognized as first observed for an ID only if the service retained that history. Neither receipt nor startup establishes that a conversion happened.
- The half-hour startup delay suits a long-running service. It can miss short desktop sessions on a design that restarts the timer at every launch.

### Gaps

- No opt-in coverage percentage or comparable first-conversion event verified.

## Endless OS activation and daily ping

### Takeaway

Endless OS has separate measurements for systems turned on and systems still active. Both can be counted without sending a dedicated installation ID. [Project README](https://github.com/endlessm/eos-phone-home/blob/9aa5ab4731bf913abc21a118a14c67398b2f793b/README.md#L8-L14)

### Cited Findings

- `eos-phone-home` sends a JSON PUT to `/v1/activate` when its local `/var/lib/eos-phone-home/activated` marker is absent and creates that marker only after the server replies with `success: true`. The activation payload includes image, release, vendor, product, live mode and dual boot. [Fields, paths and endpoints](https://github.com/endlessm/eos-phone-home/blob/9aa5ab4731bf913abc21a118a14c67398b2f793b/eos-phone-home#L70-L96) [Response and marker](https://github.com/endlessm/eos-phone-home/blob/9aa5ab4731bf913abc21a118a14c67398b2f793b/eos-phone-home#L314-L365)
- `/v1/ping` includes a count of past successful pings. The client only increments the persistent local count after success. Its normal cadence gates on the file's modification time and a 24-hour interval. Live systems skip the normal ping. A systemd timer runs immediately when activated and every three hours after the service goes inactive. [Ping logic](https://github.com/endlessm/eos-phone-home/blob/9aa5ab4731bf913abc21a118a14c67398b2f793b/eos-phone-home#L367-L411) [Timer](https://github.com/endlessm/eos-phone-home/blob/9aa5ab4731bf913abc21a118a14c67398b2f793b/eos-phone-home.timer#L1-L8)

### Inferences

- The marker can model a first successful GUI conversion if the application writes it when that event is acknowledged. With no server-side idempotency key, an accepted request whose acknowledgment is lost can count twice on retry. A local marker surviving or being erased determines whether the same configuration can trigger another activation.

### Gaps

- The source establishes client behavior. The server's current aggregation and deduplication were not verified.
