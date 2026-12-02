"""Calidus registration client path and null-apikey handling (GH #34)."""

from unittest.mock import AsyncMock, MagicMock

import pytest

from openblockperf.apiclient.base import BlockperfApiBase
from openblockperf.apiclient.client import BlockperfApiClient
from openblockperf.apiclient.models import SubmitSignedChallengeResponse
from openblockperf.config import AppSettings
from openblockperf.errors import ApiError


def test_parse_response_rejects_null_body_with_model():
    api = BlockperfApiBase(pool=MagicMock(), api_key=None)
    response = MagicMock()
    response.json.return_value = None

    with pytest.raises(ApiError, match="null response body"):
        api._parse_response(response, SubmitSignedChallengeResponse)


def test_parse_response_accepts_apikey_payload():
    api = BlockperfApiBase(pool=MagicMock(), api_key=None)
    response = MagicMock()
    response.json.return_value = {"apikey": "pk_calidus_test"}

    parsed = api._parse_response(response, SubmitSignedChallengeResponse)
    assert isinstance(parsed, SubmitSignedChallengeResponse)
    assert parsed.apikey == "pk_calidus_test"


@pytest.mark.asyncio
async def test_submit_signed_challenge_uses_calidus_submit_path():
    settings = AppSettings(api_url="https://edge.example.test/mainnet/api/v0")
    api = BlockperfApiClient(settings, service_mode=False)
    api._api.post = AsyncMock(  # type: ignore[method-assign]
        return_value=SubmitSignedChallengeResponse(apikey="pk_ok")
    )

    result = await api.submit_signed_challenge(
        signature_hex="aabb",
        pool_id_bech32="pool1test",
    )

    assert result.apikey == "pk_ok"
    path, body, model = api._api.post.await_args.args[:3]
    assert path == "/registration/calidus/submit"
    assert body.pool_id_bech32 == "pool1test"
    assert body.signature_hex == "aabb"
    assert model is SubmitSignedChallengeResponse
    await api.close()


@pytest.mark.asyncio
async def test_submit_signed_challenge_rejects_missing_apikey():
    settings = AppSettings(api_url="https://edge.example.test/mainnet/api/v0")
    api = BlockperfApiClient(settings, service_mode=False)
    api._api.post = AsyncMock(  # type: ignore[method-assign]
        return_value=SubmitSignedChallengeResponse(apikey=None)
    )

    with pytest.raises(ApiError, match="no apikey"):
        await api.submit_signed_challenge(
            signature_hex="aabb",
            pool_id_bech32="pool1test",
        )
    await api.close()


@pytest.mark.asyncio
async def test_submit_signed_challenge_rejects_null_parsed_body():
    settings = AppSettings(api_url="https://edge.example.test/mainnet/api/v0")
    api = BlockperfApiClient(settings, service_mode=False)
    # Simulate the pre-fix _parse_response behavior that returned None.
    api._api.post = AsyncMock(return_value=None)  # type: ignore[method-assign]

    with pytest.raises(ApiError, match="no apikey"):
        await api.submit_signed_challenge(
            signature_hex="aabb",
            pool_id_bech32="pool1test",
        )
    await api.close()
