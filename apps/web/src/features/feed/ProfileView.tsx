import { useEffect, useState } from 'react';
import { useAtom, useAtomValue, useSetAtom } from 'jotai';
import { profileUserIdAtom, selectedRoomIdAtom, selectedSpaceIdAtom } from '../../app/state/selection';
import { Avatar } from '../../components/Avatar';
import { Icon } from '../../components/Icon';
import { useMatrixClient } from '../../matrix/MatrixClientContext';
import { openDirectMessage } from '../../matrix/directMessages';
import { setFollowing } from '../../matrix/follows';
import { readPost } from '../../matrix/feed';
import { filterPosts, type FeedSource } from '../../matrix/globalFeed';
import { useExtendedProfile } from '../../matrix/hooks/useExtendedProfile';
import { useFollows } from '../../matrix/hooks/useFollows';
import { useGlobalFeed } from '../../matrix/hooks/useGlobalFeed';
import { useMediaUrl } from '../../matrix/hooks/useMediaUrl';
import { handleFor } from '../../matrix/roles';
import { GlobalPostList } from './GlobalPostList';
import { MediaGrid } from './MediaGrid';
import { PeopleListModal } from './PeopleListModal';
import { PostComposer } from './PostComposer';
import { useComposerTargets } from './useComposerTargets';
import { useInfiniteScroll } from './useInfiniteScroll';
import { useKeptScroll } from './useKeptScroll';
import { useLikedPosts, usePinnedGlobalPost } from './profileData';
import { getOwnProfileRoomId } from '../../matrix/profileFeed';
import { copyStyleToDraft, readProfilePageEventId } from '../../matrix/profilePageStore';
import { usePageHidden } from '../../matrix/hooks/usePageHidden';
import { ReportDialog } from './ReportDialog';
import { useProfilePage } from '../../matrix/hooks/useProfilePage';
import { ProfilePageFrame } from '../profilePage/ProfilePageFrame';
import { ProfilePageLayout } from '../profilePage/ProfilePageLayout';
import { PageOwnerContext } from '../profilePage/PageOwnerContext';
import { PageTargetContext, pageTargetAtom } from '../profilePage/PageTargetContext';
import { ShareLinkButton } from '../../components/ShareLinkButton';
import { pageLink } from '../../matrix/publicWeb';
import { readPublicWebEnabled } from '../../matrix/publicWebSwitch';
import { HeaderCommissionBadge } from '../profilePage/CommissionsBlock';
import { ProfilePageEditor } from '../profilePage/ProfilePageEditor';
import { OLD_VERSION } from '../../app/oldVersion';
import './FeedView.css';
import './ProfileView.css';
import { nameOrFallback } from '../../matrix/displayName';
import { PostSkeletons } from '../../components/Skeleton';
import { AccountSettingsModal } from '../../app/AccountSettingsModal';
import { GoLiveButton } from '../streaming/GoLive';
import { ProfileStreamCard } from '../streaming/StreamViews';
import { StreamList } from '../streaming/StreamList';
import { VideosTab } from '../watch/VideosTab';
import { openStreamAtom, streamerAtom } from '../streaming/streamerState';
import { streamToShow, useProfileStreams, useStreamBase } from '../streaming/useStream';

type ProfileTab = 'posts' | 'media' | 'likes' | 'streams' | 'videos';

/**
 * A person's page: banner, bio, Message and Follow, who they follow and who follows them, and
 * their posts — their Global posts, posts in public Spaces, and posts in Spaces you share with
 * them (you're a member of those; nobody else sees them here) — with the one they pinned first.
 * Media is the same posts as a grid of their photos and videos. Your own profile gets a composer
 * and a Likes tab, which only you can see.
 */
export function ProfileView({ userId, hidden = false }: { userId: string; hidden?: boolean }) {
  const mx = useMatrixClient();
  const myUserId = mx.getUserId() ?? '';
  const isMe = userId === myUserId;
  const setProfileUserId = useSetAtom(profileUserIdAtom);
  // Their live stream or newest replay, from their own server (docs/streaming.md), above the posts.
  // Your own is asked again whenever you go live or stop.
  const streamBase = useStreamBase(userId, mx.getDomain() ?? undefined);
  const streamerPhase = useAtomValue(streamerAtom).phase;
  const [streams, setStreams] = useProfileStreams(userId, streamBase, isMe ? streamerPhase : undefined);
  const stream = streamToShow(streams);
  const setOpenStream = useSetAtom(openStreamAtom);
  // This person's profile feed is read directly, even past the directory caps.
  // Their posts as last shown (or as the feed has them) are there at once, and only their own feeds
  // are read, for what's new since.
  const [snapshot] = useState(() => ({ key: `profile:${userId}`, keep: (source: FeedSource) => source.owner === userId }));
  const feed = useGlobalFeed(true, { users: [userId], spaces: [] }, { snapshot });
  const follows = useFollows();
  const targets = useComposerTargets(feed.publicSpaceIds);
  const { profile: extended } = useExtendedProfile(userId);
  const bannerSrc = useMediaUrl(extended.bannerUrl, { width: 1200, height: 360, method: 'crop' });
  const [basic, setBasic] = useState<{ name: string; avatarUrl?: string }>(() => {
    const user = mx.getUser(userId);
    return { name: user?.displayName || userId, avatarUrl: user?.avatarUrl };
  });
  const [followError, setFollowError] = useState<string>();
  const setSelectedSpaceId = useSetAtom(selectedSpaceIdAtom);
  const setSelectedRoomId = useSetAtom(selectedRoomIdAtom);
  const [startingDm, setStartingDm] = useState(false);
  const scroll = useKeptScroll<HTMLDivElement>(hidden);
  const [tab, setTab] = useState<ProfileTab>('posts');
  const [editingPage, setEditingPage] = useState(false);
  const [showSettings, setShowSettings] = useState(false);
  // A link to something on this page (`/@name/music/<album>`, …) opened it: hand it to the blocks once.
  const [pageTarget, setPageTarget] = useAtom(pageTargetAtom);
  const [linkedTarget] = useState(() => (pageTarget?.userId === userId ? pageTarget.target : undefined));
  useEffect(() => {
    if (linkedTarget) setPageTarget(null);
  }, [linkedTarget, setPageTarget]);
  const publicOn = isMe && readPublicWebEnabled(mx);
  const [styleCopied, setStyleCopied] = useState(false);

  // Same as the profile card's Message: reuse an existing DM or start one. Selecting the room
  // closes this page (MainPane does that for any route to a room).
  const handleMessage = async () => {
    if (startingDm) return;
    setStartingDm(true);
    setFollowError(undefined);
    try {
      const roomId = await openDirectMessage(mx, userId);
      setSelectedSpaceId(null);
      setSelectedRoomId(roomId);
    } catch (err) {
      setFollowError(err instanceof Error ? err.message : 'Couldn’t start that conversation');
      setStartingDm(false);
    }
  };

  // The global profile, for someone you may share no rooms with (so no cached User).
  useEffect(() => {
    let cancelled = false;
    mx.getProfileInfo(userId)
      .then((info) => {
        if (!cancelled) setBasic({ name: nameOrFallback(info.displayname, userId), avatarUrl: info.avatar_url });
      })
      .catch(() => undefined);
    return () => {
      cancelled = true;
    };
  }, [mx, userId]);

  const posts = filterPosts(feed.posts, { kind: 'profile', userId });
  const newCount = filterPosts(feed.pending, { kind: 'profile', userId }).length;
  const following = follows.users.includes(userId);

  // Follows are published on profiles (profileFeed.ts), and the global feed reads every listed
  // profile's state already — so who follows whom comes from the sources it loaded. Your own
  // follows are also your account data, which is current the instant you tap Follow.
  const followingList = isMe
    ? follows.users
    : (feed.sources.find((source) => source.origin.kind === 'global' && source.owner === userId)?.follows ?? []);
  const followerList = [
    ...new Set(
      feed.sources
        .filter((source) => source.origin.kind === 'global' && source.owner !== myUserId && source.follows?.includes(userId))
        .map((source) => source.owner)
    ),
    ...(following ? [myUserId] : []),
  ];
  const [peopleList, setPeopleList] = useState<'followers' | 'following'>();

  // Their profile page (matrix/profilePage.ts), from their profile room: your own from your
  // account data, anyone else's from their profile or, failing that, the feed's sources.
  const profileRoomId = isMe
    ? getOwnProfileRoomId(mx)
    : (extended.profileRoom ??
      feed.sources.find((source) => source.origin.kind === 'global' && source.owner === userId)?.roomId);
  const { page: publishedPage } = useProfilePage(profileRoomId, userId);
  // An admin can hide a reported page (docs/public-web.md). Nobody else sees it then; its owner is told.
  const pageHidden = usePageHidden(publishedPage ? userId : undefined);
  const page = pageHidden && !isMe ? undefined : publishedPage;
  const [reportingPage, setReportingPage] = useState<{ roomId: string; eventId: string }>();

  const pinnedPost = usePinnedGlobalPost(extended.pinnedPost, feed.posts, feed.sources);
  const liked = useLikedPosts(isMe && tab === 'likes');
  const listed = pinnedPost ? posts.filter((post) => post.eventId !== pinnedPost.eventId) : posts;

  const sentinelRef = useInfiniteScroll({
    hasMore: feed.hasMore && tab !== 'likes' && tab !== 'streams' && tab !== 'videos',
    loading: feed.loading || feed.loadingMore,
    onLoadMore: feed.loadMore,
  });

  const tabButton = (value: ProfileTab, label: string) => (
    <button
      type="button"
      role="tab"
      aria-selected={tab === value}
      className={tab === value ? 'nu-profile-view__tab nu-profile-view__tab--active' : 'nu-profile-view__tab'}
      data-nu-role={`profile-tab-${value}`}
      onClick={() => setTab(value)}
    >
      {label}
    </button>
  );

  return (
    <main className="nu-main-pane" data-nu-role="main-pane" style={hidden ? { display: 'none' } : undefined}>
      <div className="nu-main-pane__header" data-nu-role="main-pane-header">
        <button
          type="button"
          className="nu-main-pane__header-back nu-main-pane__header-back--always"
          data-nu-role="profile-view-back"
          title="Back"
          aria-label="Back"
          onClick={() => setProfileUserId(null)}
        >
          <Icon name="arrowLeft" size={18} />
        </button>
        <h1 className="nu-main-pane__header-name">{basic.name}</h1>
      </div>

      {editingPage && isMe && (
        <ProfilePageEditor published={page} displayName={basic.name} onClose={() => setEditingPage(false)} />
      )}
      <div
        className={page ? 'nu-feed nu-feed--page' : 'nu-feed'}
        data-nu-role="profile-view"
        ref={scroll.ref}
        onScroll={scroll.onScroll}
        style={editingPage && isMe ? { display: 'none' } : undefined}
      >
        <ProfilePageFrame page={page}>
          <PageOwnerContext.Provider value={{ userId, roomId: profileRoomId, isMe }}>
            <PageTargetContext.Provider value={linkedTarget}>
              <ProfilePageLayout
                page={page}
                showSong={!(editingPage && isMe)}
                header={
                  <>
                    <section className="nu-profile-view__card">
                      <div
                        className="nu-profile-view__banner"
                        style={bannerSrc ? { backgroundImage: `url(${bannerSrc})` } : undefined}
                        data-nu-role="profile-view-banner"
                      />
                      <div className="nu-profile-view__identity">
                        <div className="nu-profile-view__avatar">
                          <Avatar name={basic.name} mxcUrl={basic.avatarUrl ?? null} size={88} animated={extended.avatarAnimated} />
                        </div>
                        {isMe && (
                          <div className="nu-profile-view__actions">
                            <button
                              type="button"
                              className="nu-follow-button nu-follow-button--on"
                              data-nu-role="profile-edit-page"
                              onClick={() => setEditingPage(true)}
                            >
                              {page ? 'Edit page' : 'Build your page'}
                            </button>
                            <ShareLinkButton url={pageLink(userId)} label="Share" title={basic.name} className="nu-follow-button nu-follow-button--on" role="profile-share" />
                            <GoLiveButton />
                            {/* Settings live on the rail, which a phone doesn't show: this is their way there. */}
                            <button
                              type="button"
                              className="nu-follow-button nu-follow-button--on nu-profile-view__settings"
                              data-nu-role="profile-settings"
                              title="Settings"
                              aria-label="Settings"
                              onClick={() => setShowSettings(true)}
                            >
                              <Icon name="settings" size={16} />
                            </button>
                          </div>
                        )}
                        {!isMe && (
                          <div className="nu-profile-view__actions">
                            <button
                              type="button"
                              className="nu-follow-button nu-follow-button--on"
                              data-nu-role="profile-message"
                              disabled={startingDm}
                              onClick={() => void handleMessage()}
                            >
                              {startingDm ? 'Opening…' : 'Message'}
                            </button>
                            <button
                              type="button"
                              className={following ? 'nu-follow-button nu-follow-button--on' : 'nu-follow-button'}
                              data-nu-role="profile-follow"
                              aria-pressed={following}
                              onClick={() => {
                                setFollowError(undefined);
                                setFollowing(mx, 'user', userId).catch((err) =>
                                  setFollowError(err instanceof Error ? err.message : 'Couldn’t update follows')
                                );
                              }}
                            >
                              {following ? 'Following' : 'Follow'}
                            </button>
                            <ShareLinkButton url={pageLink(userId)} label="Share" title={basic.name} className="nu-follow-button nu-follow-button--on" role="profile-share" />
                            {page && (
                              <button
                                type="button"
                                className="nu-follow-button nu-follow-button--on"
                                data-nu-role="profile-copy-style"
                                disabled={styleCopied}
                                title="Use this page's colours, background and fonts on your own page"
                                onClick={() => {
                                  setFollowError(undefined);
                                  copyStyleToDraft(mx, page.style)
                                    .then(() => setStyleCopied(true))
                                    .catch((err) => setFollowError(err instanceof Error ? err.message : 'Couldn’t copy this style'));
                                }}
                              >
                                {styleCopied ? 'Style copied' : 'Copy style'}
                              </button>
                            )}
                          </div>
                        )}
                      </div>
                      <h2 className="nu-profile-view__name">
                        {basic.name}
                        {stream?.state === 'live' && (
                          <span className="nu-live-badge nu-profile-view__live" data-nu-role="profile-live-badge">
                            LIVE
                          </span>
                        )}
                      </h2>
                      <p className="nu-profile-view__handle">{handleFor(userId)}</p>
                      {page?.blocks.some((block) => block.type === 'commissions') && (
                        <p className="nu-profile-view__commissions">
                          <HeaderCommissionBadge roomId={profileRoomId} />
                        </p>
                      )}
                      {extended.bio && <p className="nu-profile-view__bio">{extended.bio}</p>}
                      <p className="nu-profile-view__counts">
                        <button type="button" className="nu-profile-view__count-link" data-nu-role="profile-following" onClick={() => setPeopleList('following')}>
                          <strong>{followingList.length}</strong> Following
                        </button>
                        <button type="button" className="nu-profile-view__count-link" data-nu-role="profile-followers" onClick={() => setPeopleList('followers')}>
                          <strong>{feed.loading && !isMe ? '…' : followerList.length}</strong> {followerList.length === 1 ? 'Follower' : 'Followers'}
                        </button>
                      </p>
                      {followError && <p className="nu-field__error">{followError}</p>}
                      {isMe && pageHidden && (
                        <p className="nu-field__warning" data-nu-role="profile-page-hidden">
                          An admin has hidden your page after a report. Everyone else sees your plain profile until they show it again.
                        </p>
                      )}
                      {styleCopied && (
                        <p className="nu-field__hint" data-nu-role="profile-style-copied">
                          Copied to your page’s draft. Open your profile and choose Edit page to see it.
                        </p>
                      )}
                    </section>

                    {isMe && !publicOn && (
                      <p className="nu-field__hint" data-nu-role="profile-share-hint">
                        Only people signed in to Purrlor can open your link until you show your page to everyone (Edit page, or Settings → Privacy).
                      </p>
                    )}
                    {page && !isMe && profileRoomId && (
                      <p className="nu-profile-page__report">
                        <button
                          type="button"
                          data-nu-role="profile-report-page"
                          onClick={() => {
                            setFollowError(undefined);
                            readProfilePageEventId(mx, profileRoomId)
                              .then((eventId) =>
                                eventId ? setReportingPage({ roomId: profileRoomId, eventId }) : setFollowError('Couldn’t find this page to report it')
                              )
                              .catch(() => setFollowError('Couldn’t find this page to report it'));
                          }}
                        >
                          Report this page
                        </button>
                      </p>
                    )}

                  </>
                }
                posts={
                  <div className={page ? 'nu-profile-page__posts' : 'nu-profile-view__posts'}>
                    {stream && streamBase !== undefined && (
                      <ProfileStreamCard base={streamBase} stream={stream} mx={mx} onOpen={() => setOpenStream({ owner: userId, streamId: stream.id })} />
                    )}
                    <div className="nu-profile-view__tabs" role="tablist">
                      {tabButton('posts', 'Posts')}
                      {tabButton('media', 'Media')}
                      {(isMe || (streams?.length ?? 0) > 0) && tabButton('streams', 'Streams')}
                      {tabButton('videos', 'Videos')}
                      {isMe && tabButton('likes', 'Likes')}
                    </div>

                    {tab === 'posts' && (
                      <>
                        {isMe && !OLD_VERSION && <PostComposer targets={targets} ready={feed.directoryLoaded} placeholder="Post something…" onPublished={feed.addSource} />}
                        {newCount > 0 && (
                          <button
                            type="button"
                            className="nu-feed__new-posts"
                            data-nu-role="profile-new-posts"
                            onClick={() => {
                              feed.showNew();
                              scroll.ref.current?.scrollTo({ top: 0, behavior: 'smooth' });
                            }}
                          >
                            <Icon name="arrowUp" size={14} />
                            {newCount === 1 ? '1 new post' : `${newCount} new posts`}
                          </button>
                        )}
                        {pinnedPost && (
                          <div className="nu-profile-view__pinned" data-nu-role="profile-pinned">
                            <span className="nu-profile-view__pinned-label">
                              <Icon name="pin" size={13} />
                              Pinned
                            </span>
                            <GlobalPostList posts={[pinnedPost]} targets={targets} onReposted={feed.addSource} />
                          </div>
                        )}
                        <GlobalPostList posts={listed} targets={targets} onReposted={feed.addSource} />
                        {!feed.loading && posts.length === 0 && !pinnedPost && (
                          <p className="nu-feed__status" data-nu-role="profile-view-empty">
                            {isMe ? 'You haven’t posted anywhere yet.' : `${basic.name} hasn’t posted anywhere you can see.`}
                          </p>
                        )}
                      </>
                    )}

                    {tab === 'media' && (
                      <>
                        <MediaGrid posts={posts} />
                        {!feed.loading && !feed.hasMore && !posts.some((post) => readPost(post.event)?.attachments?.length) && (
                          <p className="nu-feed__status" data-nu-role="profile-media-empty">
                            {isMe ? 'Photos and videos you post show up here.' : `${basic.name} hasn’t posted any photos or videos you can see.`}
                          </p>
                        )}
                      </>
                    )}

                    {tab === 'streams' && streamBase !== undefined && (
                      <StreamList
                        base={streamBase}
                        owner={userId}
                        mx={mx}
                        streams={streams ?? []}
                        setStreams={setStreams}
                        onOpen={(opened) => setOpenStream({ owner: userId, streamId: opened.id })}
                      />
                    )}

                    {tab === 'videos' && <VideosTab userId={userId} name={basic.name} isMe={isMe} />}

                    {tab === 'likes' && isMe && (
                      <>
                        <p className="nu-profile-view__private-note">
                          <Icon name="eyeOff" size={13} />
                          Only you can see your likes.
                        </p>
                        <GlobalPostList posts={liked.posts} targets={targets} onReposted={feed.addSource} />
                        {liked.loading && <p className="nu-feed__status">Loading your likes…</p>}
                        {!liked.loading && liked.posts.length === 0 && (
                          <p className="nu-feed__status" data-nu-role="profile-likes-empty">
                            Posts you like show up here.
                          </p>
                        )}
                      </>
                    )}

                    {tab !== 'likes' && tab !== 'streams' && tab !== 'videos' && feed.loading && posts.length === 0 && <PostSkeletons count={2} />}
                    {tab !== 'likes' && tab !== 'streams' && tab !== 'videos' && (feed.loading || feed.loadingMore) && (
                      <p className="nu-feed__status">{feed.loading ? 'Loading posts…' : 'Loading older posts…'}</p>
                    )}
                  </div>
                }
              />
            </PageTargetContext.Provider>
          </PageOwnerContext.Provider>
        </ProfilePageFrame>
        <div ref={sentinelRef} className="nu-feed__sentinel" aria-hidden="true" />
      </div>

      {showSettings && <AccountSettingsModal onClose={() => setShowSettings(false)} />}
      {reportingPage && (
        <ReportDialog
          roomId={reportingPage.roomId}
          eventId={reportingPage.eventId}
          ownerId={userId}
          what="page"
          onClose={() => setReportingPage(undefined)}
        />
      )}
      {peopleList && (
        <PeopleListModal
          title={peopleList === 'followers' ? `Followers of ${basic.name}` : `${basic.name} follows`}
          userIds={peopleList === 'followers' ? followerList : followingList}
          emptyText={
            peopleList === 'followers'
              ? 'No followers yet.'
              : isMe
                ? 'You aren’t following anyone yet.'
                : `${basic.name} isn’t following anyone yet.`
          }
          {...(peopleList === 'followers' &&
            feed.directoryTruncated && {
              note: 'Counted from the profiles this server lists, so a few may be missing on a very big server.',
            })}
          onClose={() => setPeopleList(undefined)}
        />
      )}
    </main>
  );
}
