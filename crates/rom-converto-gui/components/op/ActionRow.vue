<script setup lang="ts">
import { computed } from "vue";
import { useQueueStore } from "~/stores/queue";
import type { DryRunJob } from "~/composables/useDryRun";
import { basename } from "~/composables/useDerivedPath";
import PrimaryButton from "~/components/ui/PrimaryButton.vue";
import DryRunButton from "~/components/op/DryRunButton.vue";
import {
	combinedArgs,
	opCommand,
	opProgressKey,
	requestPath,
	withSourceRoot,
} from "~/lib/opdefs/types";
import type { OpDef, OpStore, StagedItem } from "~/lib/opdefs/types";

const props = defineProps<{
	def: OpDef;
	store: OpStore;
	items: StagedItem[];
}>();

const emit = defineEmits<{ enqueued: [] }>();

const queue = useQueueStore();

const count = computed(() => props.items.length);
const blockedReason = computed(() => props.def.runBlocked?.(props.store, props.items) ?? null);
const blocked = computed(() => !!blockedReason.value);
const label = computed(() => (count.value > 0 ? `Add ${count.value} to queue` : "Nothing staged"));

// Every job owns a unique task id, which is what the backend's cancel registry
// keys on. A def's fixed progress key travels separately so its page can bind
// to a channel it knows ahead of time.
function taskIdFor(): string {
	return `job-${crypto.randomUUID()}`;
}

function progressKeyFor(): string | undefined {
	return opProgressKey(props.def, props.store);
}

function enqueue() {
	if (!count.value || blocked.value) return;
	const taskId = taskIdFor();
	const args = combinedArgs(props.def, props.store, props.items, taskId);
	if (args) {
		queue.enqueue([
			{
				name: basename(requestPath(args, "output")) || `${count.value} files`,
				opLabel: props.def.opLabel,
				command: opCommand(props.def, props.store),
				args,
				taskId,
				progressKey: progressKeyFor(),
				chips: props.def.chips(props.store),
				resultKind: props.def.resultKind,
				routeBack: { storeId: props.def.storeId },
				inputBytes: props.items.reduce((n, item) => n + item.size, 0),
			},
		]);
		emit("enqueued");
		return;
	}
	const groupId = props.store.reportFile ? crypto.randomUUID() : undefined;
	const specs = props.items.map((item) => {
		const taskId = taskIdFor();
		return {
			name: item.name,
			opLabel: props.def.opLabel,
			command: opCommand(props.def, props.store),
			args: withSourceRoot(props.def.buildArgs(props.store, item, taskId), item),
			taskId,
			progressKey: progressKeyFor(),
			chips: props.def.chips(props.store),
			resultKind: props.def.resultKind,
			routeBack: { storeId: props.def.storeId },
			groupId,
			inputBytes: item.size,
		};
	});
	queue.enqueue(specs);
	emit("enqueued");
}

function dryRunJobs(): DryRunJob[] {
	const command = opCommand(props.def, props.store);
	const args = combinedArgs(props.def, props.store, props.items, taskIdFor());
	if (args) return [{ command, args, source: props.items[0]!.path }];
	return props.items.map((item) => ({
		command,
		args: withSourceRoot(props.def.buildArgs(props.store, item, taskIdFor()), item),
		source: item.path,
	}));
}
</script>

<template>
	<div class="rc-actions">
		<PrimaryButton :disabled="count === 0 || blocked" @click="enqueue">{{ label }}</PrimaryButton>
		<DryRunButton v-if="def.showDryRun !== false" :disabled="count === 0 || blocked" :jobs="dryRunJobs" />
		<span class="rc-actions__note">{{ (def.showBlockedReason && blockedReason) || def.actionNote }}</span>
	</div>
</template>

<style scoped>
.rc-actions {
	display: flex;
	flex-wrap: wrap;
	align-items: center;
	gap: 10px 12px;
}

.rc-actions__note {
	flex: 1 1 260px;
	min-width: 0;
	font-size: var(--fs-sm);
	color: var(--t4);
	line-height: var(--lh-body);
	text-wrap: pretty;
}
</style>
