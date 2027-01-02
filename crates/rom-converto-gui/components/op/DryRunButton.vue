<script setup lang="ts">
import { computed, ref } from "vue";
import { useDryRun, type DryRunJob } from "~/composables/useDryRun";
import PrimaryButton from "~/components/ui/PrimaryButton.vue";
import DryRunModal from "~/components/modals/DryRunModal.vue";

const props = defineProps<{
	disabled: boolean;
	// Built on click, from the options at that moment.
	jobs: () => DryRunJob[];
}>();

const { running, progress, result, start, cancel, close } = useDryRun();
// The count changes on every step, so only the phase before it is announced.
const steps = computed(() => progress.value.match(/,? (\d+ of \d+|\d+%)$/)?.[0] ?? "");

const button = ref<InstanceType<typeof PrimaryButton> | null>(null);

// Cancel goes away once the run stops, so the focus moves off it first.
function stop() {
	(button.value?.$el as HTMLElement).focus();
	cancel();
}
</script>

<template>
	<PrimaryButton ref="button" variant="outlined" :disabled="disabled" :busy="running" @click="start(props.jobs())">Dry run</PrimaryButton>
	<span role="status" class="rc-dry-status">
		<template v-if="running">{{ progress.slice(0, progress.length - steps.length) }}<span aria-hidden="true">{{ steps }}</span></template>
	</span>
	<button v-if="running" type="button" class="rc-dry-cancel" @click="stop">Cancel</button>
	<DryRunModal v-if="result" :result="result" @close="close" />
</template>

<style scoped>
/* The live region is always in the tree so its first text is announced. While
   empty it leaves the flex flow, so the row around it keeps its gaps. */
.rc-dry-status {
	min-width: 0;
	font-size: var(--fs-md);
	line-height: var(--lh-body);
	font-variant-numeric: tabular-nums;
	color: var(--t2);
}

.rc-dry-status:empty {
	position: absolute;
}

.rc-dry-cancel {
	flex: none;
	height: var(--ctl-h);
	padding: 0 6px;
	background: none;
	border: none;
	border-radius: var(--r-sm);
	color: var(--t3);
	font-size: var(--fs-md);
	text-decoration: underline;
	text-underline-offset: 3px;
	cursor: pointer;
}

.rc-dry-cancel:hover {
	color: var(--t0);
}
</style>
