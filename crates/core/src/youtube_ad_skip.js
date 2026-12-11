// Pemblokir bawaan (mode stealth): melewati iklan video YouTube di content
// world terpisah (`mb-ad-skip`), sehingga variabel dan observer-nya tidak
// terlihat oleh script halaman YouTube.
//
// Di domain YouTube, content rule list EasyList/EasyPrivacy dilepas supaya
// deteksi anti-adblock YouTube tidak melihat request iklan yang diblokir.
// Script ini mengamati seluruh `.html5-video-player` (menghindari salah pilih
// preview player): saat iklan (`ad-showing` / `ad-interrupting`), tombol
// "Lewati" diklik, video dibisukan, dipercepat 16x, dan digeser mendekati
// akhir durasi. Setelah iklan selesai, kecepatan dan suara pengguna
// dikembalikan seperti semula.
(function () {
  if (!/(^|\.)(youtube\.com|youtube-nocookie\.com)$/.test(location.hostname) || window.__mbAdSkip) return;
  window.__mbAdSkip = true;

  var SKIP = [
    '.ytp-skip-ad-button',
    '.ytp-ad-skip-button',
    '.ytp-ad-skip-button-modern',
    '.ytp-ad-skip-button-slot button',
    'button[id^="skip-button"]',
  ].join(',');

  var OVERLAY = [
    '.ytp-ad-overlay-close-button',
    '.ytp-ad-overlay-close-container button',
  ].join(',');

  var players = new WeakMap();
  var watchedVideos = new WeakSet();
  var watchedModules = new WeakSet();

  function isAd(player) {
    return player.classList.contains('ad-showing') || player.classList.contains('ad-interrupting');
  }

  function isVisible(el) {
    if (!el || el.disabled) return false;
    var style = getComputedStyle(el);
    return style.display !== 'none' && style.visibility !== 'hidden' && style.opacity !== '0';
  }

  function stateFor(player) {
    var s = players.get(player);
    if (!s) {
      s = { inAd: false, seenContent: false, userRate: 1, userMuted: false };
      players.set(player, s);
    }
    return s;
  }

  function watchVideo(player, video) {
    if (!video || watchedVideos.has(video)) return;
    watchedVideos.add(video);
    var onEvent = function () {
      if (isAd(player)) handlePlayer(player);
    };
    video.addEventListener('ratechange', onEvent);
    video.addEventListener('loadedmetadata', onEvent);
    video.addEventListener('durationchange', onEvent);
  }

  function watchPlayer(player) {
    var s = stateFor(player);
    if (!s.observed) {
      s.observed = true;
      var mo = new MutationObserver(function () {
        handlePlayer(player);
      });
      mo.observe(player, { attributes: true, attributeFilter: ['class'] });
    }
    var mod = player.querySelector('.ytp-ad-module');
    if (mod && !watchedModules.has(mod)) {
      watchedModules.add(mod);
      var modObserver = new MutationObserver(function () {
        if (isAd(player)) handlePlayer(player);
      });
      modObserver.observe(mod, { childList: true, subtree: true });
    }
  }

  function clickSkip(player) {
    var buttons = player.querySelectorAll(SKIP);
    for (var i = 0; i < buttons.length; i++) {
      if (isVisible(buttons[i])) {
        buttons[i].click();
      }
    }
  }

  function handlePlayer(player) {
    watchPlayer(player);
    var overlay = player.querySelector(OVERLAY);
    if (overlay && isVisible(overlay)) overlay.click();

    var video = player.querySelector('video');
    if (video) watchVideo(player, video);

    var s = stateFor(player);
    if (isAd(player)) {
      if (!s.inAd) {
        if (!s.seenContent && video) {
          var r = video.playbackRate;
          s.userRate = r > 0 && r <= 4 ? r : 1;
          s.userMuted = !!video.muted;
        }
        s.inAd = true;
      }
      clickSkip(player);
      if (video) {
        if (!video.muted) video.muted = true;
        if (video.playbackRate !== 16) {
          try { video.playbackRate = 16; } catch (e) {}
        }
        if (
          video.readyState >= 2 &&
          Number.isFinite(video.duration) &&
          video.duration > 0.2 &&
          video.duration < 3600
        ) {
          var target = Math.max(0, video.duration - 0.1);
          if (video.currentTime < target - 0.2) {
            try { video.currentTime = target; } catch (e) {}
          }
        }
      }
      return;
    }

    if (!video) return;
    if (s.inAd) {
      s.inAd = false;
      try { video.playbackRate = s.userRate || 1; } catch (e) {}
      video.muted = !!s.userMuted;
    }
    s.seenContent = true;
    s.userRate = video.playbackRate || 1;
    s.userMuted = !!video.muted;
  }

  function scan() {
    var list = document.querySelectorAll('.html5-video-player');
    for (var i = 0; i < list.length; i++) {
      handlePlayer(list[i]);
    }
  }

  scan();
  setInterval(scan, 250);
})();
