"""Optional local detector for evaluating the people-presence graph on archive previews."""

from . import db, process

STEP = "people-present"
MODEL = "opencv-hog-person"


def run(con, cfg):
    import cv2
    import numpy as np

    if not hasattr(cv2, "HOGDescriptor"):
        raise ImportError("OpenCV HOGDescriptor is unavailable")
    detector = cv2.HOGDescriptor()
    detector.setSVMDetector(cv2.HOGDescriptor_getDefaultPeopleDetector())
    pending = con.execute("""
        SELECT f.id FROM files f WHERE f.kind='image' AND f.trashed_at IS NULL
        AND NOT EXISTS (SELECT 1 FROM results r WHERE r.file_id=f.id AND r.step=? AND r.model=?)
        ORDER BY f.id
        """, (STEP, MODEL)).fetchall()
    counted = 0
    for (fid,) in pending:
        preview = process.preview_path(cfg, fid)
        try:
            content = preview.read_bytes()
        except FileNotFoundError:
            continue
        if not content:
            continue
        image = cv2.imdecode(np.frombuffer(content, dtype="uint8"), cv2.IMREAD_GRAYSCALE)
        # OpenCV's built-in HOG person detector expects at least one full detection window.
        if image is None or image.shape[0] < detector.winSize[1] or image.shape[1] < detector.winSize[0]:
            continue
        rectangles, _ = detector.detectMultiScale(image)
        with con:
            db.save_result(con, fid, STEP, MODEL, {"present": len(rectangles) > 0})
        counted += 1
    if counted:
        from . import fusion
        with con:
            fusion.mark_outings_changed(con, refresh_probes=True)
    return counted
