/* ============================================================================
   Kino Launch Site — Page-local choreography & Cinema Deck
   Leaves scrollcraft.js untouched; reads --sc-p and coordinates:
   1. Fine-pointer dimensional hero parallax
   2. Cinema Showcase Deck (Act 4 Peak — 3 real uncropped views + side EQ)
   3. OS install tabs & copy-to-clipboard
   ============================================================================ */

(function () {
  'use strict';

  var reduce = matchMedia('(prefers-reduced-motion: reduce)').matches;
  var finePointer = matchMedia('(hover: hover) and (pointer: fine)').matches;

  // Mount the ScrollCraft engine cleanly
  if (window.ScrollCraft) {
    window.ScrollCraft.mount(document);
  }

  // --------------------------------------------------------------------------
  // 0. Global sliding segmented-control thumb helper
  // --------------------------------------------------------------------------
  var sliderControllers = [];

  function createSlidingControl(container, itemSelector, emberTheme) {
    if (!container) return { update: function () {} };
    var thumb = container.querySelector('.seg-thumb');
    if (!thumb) {
      thumb = document.createElement('span');
      thumb.className = 'seg-thumb' + (emberTheme ? ' seg-thumb--ember' : '');
      thumb.setAttribute('aria-hidden', 'true');
      container.insertBefore(thumb, container.firstChild);
    }

    function update(instant) {
      var active = container.querySelector(itemSelector + '.is-active');
      if (!active || container.offsetWidth === 0) {
        thumb.classList.remove('is-ready');
        return;
      }
      if (instant) {
        thumb.style.transition = 'none';
      }
      thumb.style.width = active.offsetWidth + 'px';
      thumb.style.height = active.offsetHeight + 'px';
      thumb.style.transform = 'translate3d(' + active.offsetLeft + 'px, ' + active.offsetTop + 'px, 0)';
      thumb.classList.add('is-ready');
      if (instant) {
        void thumb.offsetWidth;
        thumb.style.transition = '';
      }
    }

    var ctrl = { update: update };
    sliderControllers.push(ctrl);

    requestAnimationFrame(function () { update(true); });
    if (document.fonts && document.fonts.ready) {
      document.fonts.ready.then(function () { update(true); });
    }
    return ctrl;
  }

  window.addEventListener('resize', function () {
    sliderControllers.forEach(function (c) { c.update(true); });
  }, { passive: true });

  // --------------------------------------------------------------------------
  // 1. Dimensional hero subtle fine-pointer parallax (never captures pointer)
  // --------------------------------------------------------------------------
  var hero = document.getElementById('chapter-opening');
  if (hero && finePointer && !reduce) {
    var tx = 0, ty = 0, cx = 0, cy = 0, rafId = 0;

    function tickHeroPointer() {
      cx += (tx - cx) * 0.1;
      cy += (ty - cy) * 0.1;
      hero.style.setProperty('--hero-px', cx.toFixed(2) + 'px');
      hero.style.setProperty('--hero-py', cy.toFixed(2) + 'px');
      if (Math.abs(tx - cx) > 0.08 || Math.abs(ty - cy) > 0.08) {
        rafId = requestAnimationFrame(tickHeroPointer);
      } else {
        rafId = 0;
      }
    }

    hero.addEventListener('pointermove', function (e) {
      var r = hero.getBoundingClientRect();
      var nx = ((e.clientX - r.left) / Math.max(r.width, 1) - 0.5) * 2;
      var ny = ((e.clientY - r.top) / Math.max(r.height, 1) - 0.5) * 2;
      tx = nx * 12;
      ty = ny * 9;
      if (!rafId) rafId = requestAnimationFrame(tickHeroPointer);
    }, { passive: true });

    hero.addEventListener('pointerleave', function () {
      tx = 0;
      ty = 0;
      if (!rafId) rafId = requestAnimationFrame(tickHeroPointer);
    }, { passive: true });
  }

  // --------------------------------------------------------------------------
  // 2. Cinema Showcase Deck (Act 4 Peak — 3 uncropped real views)
  // --------------------------------------------------------------------------
  var deckAct = document.getElementById('chapter-deck');
  var deckStage = deckAct ? deckAct.querySelector('.deck__stage') : null;
  var deckStep = document.getElementById('deck-step');
  var deckCopyWrap = document.getElementById('deck-copy-wrap');
  var deckTitle = document.getElementById('deck-phase-title');
  var deckDesc = document.getElementById('deck-phase-desc');
  var deckEqPanel = document.getElementById('deck-eq-panel');
  var eqReadout = document.getElementById('eq-readout');
  var eqViz = document.getElementById('eq-viz');

  var PHASES = [
    {
      id: 'video',
      step: '01 / 03',
      title: 'Frosted controls over the live frame',
      desc: 'Translucent controls blur the video underneath and keep the timeline, volume, speed, EQ, and subtitles handy. They fade out while you watch.',
      ambientOp: 0.28,
      hueA: 215,
      hueB: 18,
      pTarget: 0.12
    },
    {
      id: 'audio',
      step: '02 / 03',
      title: 'Audio mode with a 3-band EQ',
      desc: 'Audio mode reads embedded metadata and cover art, tints the ambient glow to match, connects with system media controls, and gives you a 3-band EQ (-12 dB to +12 dB) with 0.5× to 4.0× speed.',
      ambientOp: 0.62,
      hueA: 224,
      hueB: 16,
      pTarget: 0.50
    },
    {
      id: 'settings',
      step: '03 / 03',
      title: 'Settings and updates in one place',
      desc: 'Adjust skip intervals, loop, autoplay, hardware decoding, glass intensity, background blur, and check for new releases under Settings, Updates.',
      ambientOp: 0.34,
      hueA: 220,
      hueB: 17,
      pTarget: 0.88
    }
  ];

  var PRESETS = {
    flat:  { label: 'Flat',       bass: 0,  mid: 0,  treble: 0 },
    warm:  { label: 'Warm',       bass: 5,  mid: 1,  treble: -2 },
    vocal: { label: 'Vocal',      bass: -2, mid: 5,  treble: 2 },
    bass:  { label: 'Bass Boost', bass: 8,  mid: -1, treble: 1 }
  };

  var state = {
    phase: -1,
    manualLockUntil: 0,
    swapTimer: 0,
    eqFadeTimer: 0,
    eqAnimFrame: 0,
    eq: { bass: 0, mid: 0, treble: 0, preset: 'flat' },
    speed: 1.0
  };

  var deckPhasesBar = deckAct ? deckAct.querySelector('.deck__phases') : null;
  var eqPresetsBar = deckAct ? deckAct.querySelector('.eq-presets') : null;
  var eqSpeedsBar = deckAct ? deckAct.querySelector('.eq-speeds') : null;
  var deckPhaseSlider = createSlidingControl(deckPhasesBar, '.phase-btn', false);
  var eqPresetSlider = createSlidingControl(eqPresetsBar, '.chip-btn', true);
  var eqSpeedSlider = createSlidingControl(eqSpeedsBar, '.chip-btn', true);

  var phaseBtns = deckAct ? Array.prototype.slice.call(deckAct.querySelectorAll('.phase-btn')) : [];
  var segBtns = deckAct ? Array.prototype.slice.call(deckAct.querySelectorAll('.deck__seg')) : [];
  var segFills = deckAct ? Array.prototype.slice.call(deckAct.querySelectorAll('[data-seg-fill]')) : [];
  var detailPanels = deckAct ? Array.prototype.slice.call(deckAct.querySelectorAll('[data-detail]')) : [];
  var shotVideo = deckAct ? deckAct.querySelector('.deck__shot--video') : null;
  var shotAudio = deckAct ? deckAct.querySelector('.deck__shot--audio') : null;
  var shotSettings = deckAct ? deckAct.querySelector('.deck__shot--settings') : null;
  var eqInputs = deckAct ? Array.prototype.slice.call(deckAct.querySelectorAll('[data-eq]')) : [];
  var presetBtns = deckAct ? Array.prototype.slice.call(deckAct.querySelectorAll('[data-preset]')) : [];
  var speedBtns = deckAct ? Array.prototype.slice.call(deckAct.querySelectorAll('[data-speed]')) : [];
  var vizBars = eqViz ? Array.prototype.slice.call(eqViz.children) : [];

  function updateVisualizer(withFade) {
    if (!vizBars.length) return;
    var b = (state.eq.bass + 12) / 24;
    var m = (state.eq.mid + 12) / 24;
    var t = (state.eq.treble + 12) / 24;
    var spdFactor = 0.85 + Math.min(state.speed, 4) * 0.08;

    vizBars.forEach(function (bar, i) {
      var pos = i / (vizBars.length - 1);
      var bandVal = pos < 0.33 ? b : (pos < 0.67 ? m : t);
      var wave = 0.22 + 0.16 * Math.sin(i * 1.15 + state.speed * 1.7);
      var h = Math.max(0.18, Math.min(1, (0.28 + bandVal * 0.56 + wave) * spdFactor));
      bar.style.setProperty('--bar-h', h.toFixed(3));
    });

    if (eqReadout) {
      var presetName = PRESETS[state.eq.preset] ? PRESETS[state.eq.preset].label : 'Custom';
      var nextText = presetName + ' · ' + state.speed.toFixed(1) + '× pitch-preserved';
      if (withFade && !reduce && eqReadout.textContent !== nextText) {
        clearTimeout(state.eqFadeTimer);
        eqReadout.classList.add('is-fading');
        state.eqFadeTimer = setTimeout(function () {
          eqReadout.textContent = nextText;
          eqReadout.classList.remove('is-fading');
        }, 120);
      } else {
        eqReadout.textContent = nextText;
      }
    }
    if (deckStage && state.phase === 1) {
      var hueShift = Math.round(state.eq.bass * 1.8 - state.eq.treble * 1.3);
      deckStage.style.setProperty('--deck-hue-b', String(16 + hueShift));
    }
  }

  function animateEqBandsTo(target) {
    cancelAnimationFrame(state.eqAnimFrame);
    var bands = ['bass', 'mid', 'treble'];
    var startVals = { bass: state.eq.bass, mid: state.eq.mid, treble: state.eq.treble };
    var outs = bands.map(function (b) { return deckAct ? deckAct.querySelector('[data-eq-out="' + b + '"]') : null; });

    if (reduce) {
      bands.forEach(function (band, idx) {
        state.eq[band] = target[band];
        var inp = deckAct.querySelector('[data-eq="' + band + '"]');
        if (inp) inp.value = String(target[band]);
        if (outs[idx]) outs[idx].textContent = (target[band] > 0 ? '+' : '') + target[band] + ' dB';
      });
      updateVisualizer(false);
      return;
    }

    outs.forEach(function (o) { if (o) o.classList.add('is-fading'); });
    var startTime = performance.now();
    var duration = 220;

    function step(now) {
      var t = Math.min(1, (now - startTime) / duration);
      var ease = 1 - Math.pow(1 - t, 3);
      bands.forEach(function (band, idx) {
        var cur = Math.round(startVals[band] + (target[band] - startVals[band]) * ease);
        state.eq[band] = cur;
        var inp = deckAct.querySelector('[data-eq="' + band + '"]');
        if (inp) inp.value = String(cur);
        if (outs[idx]) outs[idx].textContent = (cur > 0 ? '+' : '') + cur + ' dB';
      });
      updateVisualizer(false);
      if (t < 1) {
        state.eqAnimFrame = requestAnimationFrame(step);
      } else {
        outs.forEach(function (o) { if (o) o.classList.remove('is-fading'); });
      }
    }
    state.eqAnimFrame = requestAnimationFrame(step);
  }

  function updateProgressSegments(clamped) {
    segFills.forEach(function (el, i) {
      var start = i / 3;
      var end = (i + 1) / 3;
      var local = Math.max(0, Math.min(1, (clamped - start) / (end - start)));
      el.style.setProperty('--seg-p', local.toFixed(3));
    });
  }

  function swapCopy(cfg, instant) {
    if (!deckTitle || !deckDesc) return;
    if (instant || reduce || !deckCopyWrap) {
      deckTitle.textContent = cfg.title;
      deckDesc.textContent = cfg.desc;
      return;
    }
    clearTimeout(state.swapTimer);
    deckCopyWrap.classList.add('is-swapping');
    state.swapTimer = setTimeout(function () {
      deckTitle.textContent = cfg.title;
      deckDesc.textContent = cfg.desc;
      deckCopyWrap.classList.remove('is-swapping');
    }, 130);
  }

  function applyDeckState(p, forcePhase) {
    if (!deckAct || !deckStage) return;
    var clamped = Math.max(0, Math.min(1, p));
    var idx = typeof forcePhase === 'number'
      ? forcePhase
      : (clamped < 0.34 ? 0 : clamped < 0.68 ? 1 : 2);

    updateProgressSegments(clamped);

    var changed = idx !== state.phase;
    var initial = state.phase === -1;
    state.phase = idx;
    var cfg = PHASES[idx];

    if (changed) {
      if (deckStep) deckStep.textContent = cfg.step;
      swapCopy(cfg, initial);

      phaseBtns.forEach(function (btn, bi) {
        var active = bi === idx;
        btn.classList.toggle('is-active', active);
        btn.setAttribute('aria-selected', active ? 'true' : 'false');
      });
      deckPhaseSlider.update(initial);

      detailPanels.forEach(function (panel) {
        var panelIdx = parseInt(panel.getAttribute('data-detail'), 10);
        panel.classList.toggle('is-active', panelIdx === idx);
      });

      if (shotVideo) shotVideo.classList.toggle('is-visible', idx === 0);
      if (shotAudio) shotAudio.classList.toggle('is-visible', idx === 1);
      if (shotSettings) shotSettings.classList.toggle('is-visible', idx === 2);

      deckStage.style.setProperty('--deck-ambient-op', String(cfg.ambientOp));
      deckStage.style.setProperty('--deck-hue-a', String(cfg.hueA));
      deckStage.style.setProperty('--deck-hue-b', String(cfg.hueB));
      if (idx === 1) {
        updateVisualizer(false);
        requestAnimationFrame(function () {
          eqPresetSlider.update(true);
          eqSpeedSlider.update(true);
        });
      }
    }

    deckStage.setAttribute(
      'data-sc-verify-state',
      'phase:' + cfg.id + ';eq:' + state.eq.preset + ';spd:' + state.speed.toFixed(1)
    );
  }

  function scrollToDeckProgress(targetP) {
    if (!deckAct) return;
    var rect = deckAct.getBoundingClientRect();
    var top = rect.top + window.scrollY;
    var travel = Math.max(deckAct.offsetHeight - window.innerHeight, 1);
    var dest = top + travel * targetP;
    window.scrollTo({ top: dest, behavior: reduce ? 'auto' : 'smooth' });
  }

  if (deckAct) {
    var lastP = -1;
    function syncDeckFromScroll() {
      var raw = parseFloat(getComputedStyle(deckAct).getPropertyValue('--sc-p'));
      if (!isNaN(raw)) {
        var rounded = Math.round(raw * 1000) / 1000;
        if (rounded !== lastP && Date.now() > state.manualLockUntil) {
          lastP = rounded;
          applyDeckState(rounded);
        }
      }
    }

    window.addEventListener('scroll', syncDeckFromScroll, { passive: true });
    window.addEventListener('resize', syncDeckFromScroll, { passive: true });
    applyDeckState(0);
    updateVisualizer();

    // Phase tab buttons & progress segments jump directly to that phase
    phaseBtns.concat(segBtns).forEach(function (btn) {
      btn.addEventListener('click', function () {
        var idx = parseInt(btn.getAttribute('data-phase'), 10) || 0;
        var targetP = PHASES[idx].pTarget;
        state.manualLockUntil = Date.now() + 450;
        applyDeckState(targetP, idx);
        scrollToDeckProgress(targetP);
      });
    });

    // 3-band EQ sliders
    eqInputs.forEach(function (input) {
      input.addEventListener('input', function () {
        cancelAnimationFrame(state.eqAnimFrame);
        var band = input.getAttribute('data-eq');
        var val = parseInt(input.value, 10) || 0;
        state.eq[band] = val;
        state.eq.preset = 'custom';
        var out = deckAct.querySelector('[data-eq-out="' + band + '"]');
        if (out) out.textContent = (val > 0 ? '+' : '') + val + ' dB';
        presetBtns.forEach(function (b) { b.classList.remove('is-active'); });
        eqPresetSlider.update(false);
        updateVisualizer(false);
        applyDeckState(PHASES[1].pTarget, 1);
      });
    });

    // EQ Presets (smooth band interpolation + readout fade + sliding thumb)
    presetBtns.forEach(function (btn) {
      btn.addEventListener('click', function () {
        var key = btn.getAttribute('data-preset');
        var p = PRESETS[key];
        if (!p) return;
        state.eq.preset = key;

        presetBtns.forEach(function (b) {
          b.classList.toggle('is-active', b === btn);
        });
        eqPresetSlider.update(false);
        updateVisualizer(true);
        animateEqBandsTo(p);
        applyDeckState(PHASES[1].pTarget, 1);
      });
    });

    // Playback speed selector (0.5x to 4.0x)
    speedBtns.forEach(function (btn) {
      btn.addEventListener('click', function () {
        state.speed = parseFloat(btn.getAttribute('data-speed')) || 1.0;
        speedBtns.forEach(function (b) {
          b.classList.toggle('is-active', b === btn);
        });
        eqSpeedSlider.update(false);
        updateVisualizer(true);
        applyDeckState(PHASES[1].pTarget, 1);
      });
    });

    // Keyboard accessibility: focusing an EQ control opens Phase 1 cleanly
    if (deckEqPanel) {
      deckEqPanel.addEventListener('focusin', function () {
        if (state.phase !== 1) {
          state.manualLockUntil = Date.now() + 450;
          applyDeckState(PHASES[1].pTarget, 1);
          scrollToDeckProgress(PHASES[1].pTarget);
        }
      });
    }
  }

  // --------------------------------------------------------------------------
  // 3. OS Install Tabs (with sliding thumb + directional panel slide) & Copy
  // --------------------------------------------------------------------------
  var osTabsBar = document.querySelector('.os-tabs');
  var osTabs = Array.prototype.slice.call(document.querySelectorAll('.os-tab'));
  var osPanels = Array.prototype.slice.call(document.querySelectorAll('.os-panel'));
  var osTabSlider = createSlidingControl(osTabsBar, '.os-tab', false);
  var activeOsIndex = 0;

  function activateOsTab(os, instant) {
    var targetIdx = osTabs.findIndex(function (t) { return t.getAttribute('data-os') === os; });
    if (targetIdx === -1) return;
    var dir = targetIdx >= activeOsIndex ? '16px' : '-16px';
    activeOsIndex = targetIdx;

    osTabs.forEach(function (t, idx) {
      var active = idx === targetIdx;
      t.classList.toggle('is-active', active);
      t.setAttribute('aria-selected', active ? 'true' : 'false');
    });
    osTabSlider.update(Boolean(instant));

    osPanels.forEach(function (p) {
      var show = p.id === 'panel-' + os;
      if (show) {
        p.style.setProperty('--os-dir', dir);
        p.style.animation = 'none';
        p.hidden = false;
        void p.offsetWidth;
        if (!instant) p.style.animation = '';
      } else {
        p.hidden = true;
      }
      p.classList.toggle('is-active', show);
    });
  }

  osTabs.forEach(function (tab) {
    tab.addEventListener('click', function () {
      activateOsTab(tab.getAttribute('data-os'), false);
    });
  });

  // --------------------------------------------------------------------------
  // 4. Integrated Direct Downloads (OS auto-detect + live release sync + toast)
  // --------------------------------------------------------------------------
  var RELEASE_API = 'https://api.github.com/repos/PacostaStich/kino/releases/latest';
  var releaseData = {
    version: '0.1.5',
    assets: {
      win: {
        label: 'Download for Windows',
        shortPlatform: 'Windows x64',
        others: 'macOS & Linux available',
        file: 'Kino-0.1.5-setup.exe',
        size: '36.8 MB',
        url: 'https://github.com/PacostaStich/kino/releases/download/v0.1.5/Kino-0.1.5-setup.exe'
      },
      mac: {
        label: 'Download for macOS',
        shortPlatform: 'macOS Apple Silicon',
        others: 'Windows & Linux available',
        file: 'Kino-0.1.5-macos-arm64.dmg',
        size: '18.4 MB',
        url: 'https://github.com/PacostaStich/kino/releases/download/v0.1.5/Kino-0.1.5-macos-arm64.dmg'
      },
      linux: {
        label: 'Download for Linux',
        shortPlatform: 'Linux x86_64',
        others: 'Windows & macOS available',
        file: 'Kino-0.1.5-linux-x86_64.tar.gz',
        size: '4.4 MB',
        url: 'https://github.com/PacostaStich/kino/releases/download/v0.1.5/Kino-0.1.5-linux-x86_64.tar.gz'
      },
      linuxAppImage: {
        available: false,
        label: 'Download AppImage',
        shortPlatform: 'Linux x86_64 AppImage',
        others: 'Windows & macOS available',
        file: 'Kino-0.1.5-linux-x86_64.AppImage',
        size: 'Next release',
        url: 'https://github.com/PacostaStich/kino/releases'
      }
    }
  };

  function detectOS() {
    var platform = ((navigator.userAgentData && navigator.userAgentData.platform) || navigator.platform || '').toLowerCase();
    var ua = (navigator.userAgent || '').toLowerCase();
    var src = platform + ' ' + ua;
    if (src.indexOf('mac') !== -1 && src.indexOf('iphone') === -1 && src.indexOf('ipad') === -1) return 'mac';
    if (src.indexOf('linux') !== -1 && src.indexOf('android') === -1) return 'linux';
    return 'win';
  }

  function formatBytes(bytes) {
    if (!bytes || bytes <= 0) return '';
    var mb = bytes / (1024 * 1024);
    return mb.toFixed(1) + ' MB';
  }

  var detectedOS = detectOS();

  function renderDownloads() {
    var primary = (detectedOS === 'linux' && releaseData.assets.linuxAppImage.available)
      ? releaseData.assets.linuxAppImage
      : (releaseData.assets[detectedOS] || releaseData.assets.win);

    Array.prototype.slice.call(document.querySelectorAll('[data-download-primary]')).forEach(function (link) {
      link.setAttribute('href', primary.url);
      link.setAttribute('download', primary.file);
      var lbl = link.querySelector('[data-download-label]');
      if (lbl) lbl.textContent = primary.label;
    });

    var heroMeta = document.getElementById('hero-download-meta');
    if (heroMeta) {
      heroMeta.innerHTML =
        '<code>' + primary.file + '</code> (' + primary.size + ', ' + primary.shortPlatform + ') · ' +
        primary.others + ' · MIT License';
    }

    var heading = document.querySelector('[data-release-heading]');
    if (heading) heading.textContent = 'Download Kino ' + releaseData.version;

    var verEl = document.querySelector('[data-release-version]');
    if (verEl) verEl.textContent = 'Kino v' + releaseData.version;

    ['win', 'mac', 'linux'].forEach(function (key) {
      var asset = releaseData.assets[key];
      var link = document.querySelector('[data-asset-link="' + key + '"]');
      if (link) {
        link.setAttribute('href', asset.url);
        link.setAttribute('download', asset.file);
      }
      var fileEl = document.querySelector('[data-asset-file="' + key + '"]');
      if (fileEl) fileEl.textContent = asset.file;
      var sizeEl = document.querySelector('[data-asset-size="' + key + '"]');
      if (sizeEl && asset.size) sizeEl.textContent = asset.size;
    });

    var appImage = releaseData.assets.linuxAppImage;
    var appImageLink = document.querySelector('[data-asset-link="linux-appimage"]');
    if (appImageLink) {
      appImageLink.setAttribute('href', appImage.url);
      if (appImage.available) {
        appImageLink.setAttribute('download', appImage.file);
      } else {
        appImageLink.removeAttribute('download');
      }
    }
    var appImageFileEl = document.querySelector('[data-asset-file="linux-appimage"]');
    if (appImageFileEl) appImageFileEl.textContent = appImage.file;
    var appImageSizeEl = document.querySelector('[data-asset-size="linux-appimage"]');
    if (appImageSizeEl && appImage.size) appImageSizeEl.textContent = appImage.size;
    var appImageCtaEl = document.querySelector('[data-asset-cta="linux-appimage"]');
    if (appImageCtaEl) appImageCtaEl.textContent = appImage.available ? 'Download .AppImage' : 'View releases';
    var appImageNoteEl = document.querySelector('[data-asset-note="linux-appimage"]');
    if (appImageNoteEl) {
      appImageNoteEl.textContent = appImage.available
        ? 'Single portable file you can make executable and run directly.'
        : 'Single portable file you can make executable and run directly. Available starting with the next release.';
    }

    var appImageCmd =
      'chmod +x ' + appImage.file + '\n' +
      './' + appImage.file;
    var appImageCmdEl = document.querySelector('[data-linux-appimage-cmd]');
    if (appImageCmdEl) appImageCmdEl.textContent = appImageCmd;
    var appImageCopyBtn = document.querySelector('[data-linux-appimage-copy]');
    if (appImageCopyBtn) appImageCopyBtn.setAttribute('data-copy', appImageCmd);

    var linuxCmd =
      'tar -xzf ' + releaseData.assets.linux.file + '\n' +
      'cd Kino-' + releaseData.version + '\n' +
      'sh packaging/linux/install.sh ./kino';
    var linuxCmdEl = document.querySelector('[data-linux-install-cmd]');
    if (linuxCmdEl) linuxCmdEl.textContent = linuxCmd;
    var linuxCopyBtn = document.querySelector('[data-linux-install-copy]');
    if (linuxCopyBtn) linuxCopyBtn.setAttribute('data-copy', linuxCmd);
  }

  activateOsTab(detectedOS, true);
  renderDownloads();

  // Subtle in-page download confirmation toast
  var dlToast = document.getElementById('dl-toast');
  var dlToastText = document.getElementById('dl-toast-text');
  var dlToastTimer = 0;

  function showDownloadToast(filename) {
    if (!dlToast || !dlToastText) return;
    clearTimeout(dlToastTimer);
    dlToastText.textContent = 'Downloading ' + filename + '…';
    dlToast.hidden = false;
    requestAnimationFrame(function () {
      dlToast.classList.add('is-visible');
    });
    dlToastTimer = setTimeout(function () {
      dlToast.classList.remove('is-visible');
      dlToastTimer = setTimeout(function () {
        dlToast.hidden = true;
      }, 260);
    }, 3800);
  }

  Array.prototype.slice.call(document.querySelectorAll('[data-download-primary], [data-asset-link]')).forEach(function (link) {
    link.addEventListener('click', function () {
      var file = link.getAttribute('download');
      if (file) showDownloadToast(file);
    });
  });

  // Sync silently with latest GitHub release so future versions auto-update
  if (typeof fetch === 'function') {
    fetch(RELEASE_API, { headers: { Accept: 'application/vnd.github+json' } })
      .then(function (res) { return res.ok ? res.json() : null; })
      .then(function (json) {
        if (!json || !Array.isArray(json.assets) || !json.assets.length) return;
        var ver = String(json.tag_name || '').replace(/^v/i, '') || releaseData.version;
        var updated = false;

        json.assets.forEach(function (a) {
          var name = String(a.name || '');
          var url = String(a.browser_download_url || '');
          if (!url) return;
          if (/\.exe$/i.test(name)) {
            releaseData.assets.win.file = name;
            releaseData.assets.win.url = url;
            releaseData.assets.win.size = formatBytes(a.size) || releaseData.assets.win.size;
            updated = true;
          } else if (/\.dmg$/i.test(name)) {
            releaseData.assets.mac.file = name;
            releaseData.assets.mac.url = url;
            releaseData.assets.mac.size = formatBytes(a.size) || releaseData.assets.mac.size;
            updated = true;
          } else if (/\.AppImage$/i.test(name)) {
            releaseData.assets.linuxAppImage.available = true;
            releaseData.assets.linuxAppImage.file = name;
            releaseData.assets.linuxAppImage.url = url;
            releaseData.assets.linuxAppImage.size = formatBytes(a.size) || releaseData.assets.linuxAppImage.size;
            updated = true;
          } else if (/\.tar\.gz$/i.test(name)) {
            releaseData.assets.linux.file = name;
            releaseData.assets.linux.url = url;
            releaseData.assets.linux.size = formatBytes(a.size) || releaseData.assets.linux.size;
            updated = true;
          }
        });

        if (updated) {
          releaseData.version = ver;
          renderDownloads();
        }
      })
      .catch(function () { /* keep static v0.1.5 fallback */ });
  }

  Array.prototype.slice.call(document.querySelectorAll('.copy-btn')).forEach(function (btn) {
    btn.addEventListener('click', function () {
      var text = btn.getAttribute('data-copy') || '';
      if (navigator.clipboard && navigator.clipboard.writeText) {
        navigator.clipboard.writeText(text).then(function () {
          btn.textContent = 'Copied';
          setTimeout(function () { btn.textContent = 'Copy'; }, 1600);
        }).catch(function () {
          btn.textContent = 'Copy failed';
          setTimeout(function () { btn.textContent = 'Copy'; }, 1600);
        });
      }
    });
  });

  // --------------------------------------------------------------------------
  // 5. Smooth slide-down / slide-up animation for "Build from source" folds
  // --------------------------------------------------------------------------
  Array.prototype.slice.call(document.querySelectorAll('.source-fold')).forEach(function (details) {
    var summary = details.querySelector('summary');
    var body = details.querySelector('.source-fold__body');
    if (!summary || !body) return;

    var anim = null;
    var isClosing = false;
    var isExpanding = false;

    summary.addEventListener('click', function (e) {
      if (reduce || typeof body.animate !== 'function') return;
      e.preventDefault();

      if (isClosing || !details.open) {
        // Expand (slide down)
        isClosing = false;
        isExpanding = true;
        details.classList.remove('is-closing');
        if (anim) anim.cancel();

        details.open = true;
        var targetHeight = body.scrollHeight;

        anim = body.animate(
          [
            { height: '0px', opacity: 0, transform: 'translateY(-8px)' },
            { height: targetHeight + 'px', opacity: 1, transform: 'translateY(0px)' }
          ],
          { duration: 300, easing: 'cubic-bezier(0.22, 1, 0.36, 1)' }
        );
        anim.onfinish = function () {
          anim = null;
          isExpanding = false;
        };
        anim.oncancel = function () {
          isExpanding = false;
        };
      } else if (isExpanding || details.open) {
        // Collapse (slide up)
        isExpanding = false;
        isClosing = true;
        details.classList.add('is-closing');
        if (anim) anim.cancel();

        var startHeight = body.getBoundingClientRect().height;

        anim = body.animate(
          [
            { height: startHeight + 'px', opacity: 1, transform: 'translateY(0px)' },
            { height: '0px', opacity: 0, transform: 'translateY(-8px)' }
          ],
          { duration: 240, easing: 'cubic-bezier(0.22, 1, 0.36, 1)' }
        );
        anim.onfinish = function () {
          details.open = false;
          details.classList.remove('is-closing');
          anim = null;
          isClosing = false;
        };
        anim.oncancel = function () {
          isClosing = false;
        };
      }
    });
  });
})();
