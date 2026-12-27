<script setup lang="ts">
// Sample once in SVG user units. Decompose the track into two linear()
// easing curves so the compositor can move the light without re-laying out
// the whole SVG every frame. The same transforms scale with the viewBox.
const { path, phase } = defineProps<{ path: string; phase: number }>();
const guide = document.createElementNS("http://www.w3.org/2000/svg", "path");
guide.setAttribute("d", path);
const length = guide.getTotalLength();
const steps = 80;
const samples = Array.from({ length: steps + 1 }, (_, i) =>
  guide.getPointAtLength((length * i) / steps),
);
const initial = guide.getPointAtLength(length * phase);
function curve(axis: "x" | "y") {
  return `linear(${samples.map((point) => Math.round(point[axis] * 10) / 10000).join(",")})`;
}
const style = {
  "--phase": -phase,
  "--x": curve("x"),
  "--y": curve("y"),
  "--start-x": `${initial.x}px`,
  "--start-y": `${initial.y}px`,
};
</script>

<template>
  <g class="path-x" :style="style">
    <g class="path-y"><slot /></g>
  </g>
</template>

<style scoped>
.path-x {
  transform: translateX(var(--start-x));
}
.path-y {
  transform: translateY(var(--start-y));
}
@supports (animation-timing-function: linear(0, 1)) {
  .path-x,
  .path-y {
    animation: along-x var(--period) var(--x) infinite;
    animation-delay: calc(var(--period) * var(--phase));
  }
  .path-y {
    animation-name: along-y;
    animation-timing-function: var(--y);
  }
}
@keyframes along-x {
  from {
    transform: translateX(0);
  }
  to {
    transform: translateX(1000px);
  }
}
@keyframes along-y {
  from {
    transform: translateY(0);
  }
  to {
    transform: translateY(1000px);
  }
}
</style>
