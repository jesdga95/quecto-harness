<script lang="ts">
  import Composer from "./Composer.svelte";
  import Transcript from "./Transcript.svelte";
  import { app } from "../state/app.svelte";
  import { arriveComposer } from "../firstsend";
</script>

<!-- The header and the panel beside the conversation live in App, so the
     empty screen carries them as well. -->
<Transcript />

<div class="shrink-0 px-6 pt-2 pb-5">
  <div class="mx-auto w-full max-w-[820px]" use:arriveComposer>
    <Composer placeholder="Message the agent, @ to quote a file" compact={app.panel} />
  </div>
</div>
