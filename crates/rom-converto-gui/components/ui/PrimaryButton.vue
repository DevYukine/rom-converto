<script setup lang="ts">
withDefaults(
	defineProps<{
		variant?: "primary" | "destructive" | "outlined";
		disabled?: boolean;
		// Working on the last click: stays focusable and ignores further clicks.
		busy?: boolean;
		type?: "button" | "submit";
	}>(),
	{ variant: "primary", type: "button" },
);

defineEmits<{
	click: [MouseEvent];
}>();
</script>

<template>
	<button
		:type="type"
		:disabled="disabled"
		:aria-busy="busy || undefined"
		:aria-disabled="busy || undefined"
		class="rc-btn"
		:class="`rc-btn--${variant}`"
		@click="(e: MouseEvent) => !disabled && !busy && $emit('click', e)"
	>
		<svg v-if="busy" class="rc-btn__spin" width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="3" stroke-linecap="round" aria-hidden="true">
			<path d="M21 12a9 9 0 1 1-6.2-8.5" />
		</svg>
		<slot />
	</button>
</template>

<style scoped>
.rc-btn {
	display: inline-flex;
	align-items: center;
	justify-content: center;
	gap: 6px;
	height: 32px;
	flex: none;
	border-radius: var(--r-md);
	padding: 0 16px;
	font-size: var(--fs-md);
	font-weight: 600;
	white-space: nowrap;
	cursor: pointer;
	border: none;
}

.rc-btn:disabled {
	cursor: not-allowed;
}

.rc-btn[aria-busy] {
	cursor: progress;
}

.rc-btn__spin {
	flex: none;
	animation: rcspin 1s linear infinite;
}

.rc-btn--primary {
	background: var(--fill);
	color: var(--on-fill);
}

.rc-btn--primary:disabled {
	background: var(--a08);
	color: var(--t5);
}

.rc-btn--primary:not(:disabled, [aria-busy]):hover {
	background: var(--fill-hover);
}

.rc-btn--destructive {
	background: var(--fill-danger);
	color: var(--on-fill);
}

.rc-btn--destructive:not(:disabled, [aria-busy]):hover {
	filter: brightness(1.08);
}

.rc-btn--outlined {
	background: transparent;
	border: 1px solid var(--a18);
	color: var(--t2);
}

.rc-btn--outlined:not(:disabled):hover,
.rc-btn--outlined[aria-busy] {
	border-color: var(--a40);
}

.rc-btn--outlined[aria-busy] {
	color: var(--t0);
}

.rc-btn--outlined:disabled {
	color: var(--t5);
	border-color: var(--a10);
}
</style>
