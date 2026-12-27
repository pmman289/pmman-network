<script setup lang="ts">
defineProps<{ collapsed?: boolean }>();
</script>

<template>
  <div class="pn-brand" role="img" aria-label="Pmman Network">
    <svg
      aria-hidden="true"
      viewBox="0 0 32 32"
      width="36"
      height="36"
      fill="none"
    >
      <path
        d="M5 27V10l10-6 11 6v11l-10 6-6-3.5V13l5-3 6 3v5l-5 3"
        stroke="currentColor"
        stroke-linecap="round"
        stroke-linejoin="round"
        stroke-width="3.25"
        transform="translate(3.75 3.25) scale(.8)"
      />
    </svg>
    <span v-if="!collapsed">Pmman<small>Network</small></span>
  </div>
</template>

<style scoped>
.pn-brand {
  display: inline-flex;
  align-items: center;
  gap: 11px;
  color: var(--pn-ink);
  font: 700 21px/1 var(--pn-font);
  letter-spacing: -0.045em;
  user-select: none;
  white-space: nowrap;
}
.pn-brand svg {
  border-radius: 25%;
  color: white;
  background: linear-gradient(145deg, #5385ff, #304ee2);
  box-shadow:
    inset 0 1px 0 #ffffff45,
    0 3px 7px #224ce422;
}
.pn-brand small {
  display: block;
  margin-top: 5px;
  font-size: 9px;
  font-weight: 700;
  letter-spacing: 0.26em;
  line-height: 1;
  text-transform: uppercase;
  color: inherit;
  opacity: 0.82;
}
</style>
