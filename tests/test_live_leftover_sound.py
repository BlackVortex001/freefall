"""Sound that Live's microphone sent after Live ended in the brain."""

import asyncio
import json
from unittest.mock import AsyncMock, Mock

from freefall.server.session import HEADER
from test_live_late_disconnect_1374 import local_session


def test_what_live_still_sent_is_no_push_to_talk():
    async def run():
        s, _ = local_session()
        s.emit = AsyncMock()
        pcm = b"\1\0" * 2400
        s.media(HEADER.pack(4, 0.0, 1) + pcm)  # Live is over
        assert not s.audio and s.early is None
        s.media(HEADER.pack(2, 0.0, 2) + pcm)  # the talk keys
        await s.receive(json.dumps({"type": "live.stop", "data": {}}))  # a late one takes nothing away
        assert bytes(s.audio) == pcm
        s.live = Mock(feed_audio=Mock())
        s.media(HEADER.pack(4, 0.0, 3) + pcm)
        s.live.feed_audio.assert_called_once_with(pcm)

    asyncio.run(run())
