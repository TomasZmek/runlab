FROM python:3.13-slim
WORKDIR /app
RUN pip install --no-cache-dir "garminconnect==0.3.22" fastapi "uvicorn[standard]"
COPY app.py login.py ./
ENV GARMIN_TOKENSTORE=/data/tokens
EXPOSE 8001
CMD ["uvicorn", "app:app", "--host", "0.0.0.0", "--port", "8001"]
